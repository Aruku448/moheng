use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};

use rusqlite::{Connection, Result, params};

const MIN_CHUNK: usize = 4 * 1024;
const MAX_CHUNK: usize = 16 * 1024;
const OVERLAP_CHARS: usize = 128;
const GEAR_WARMUP: usize = 64;
// 12 MSB bits set => ~1/4096 cut chance per byte after MIN_CHUNK (~8 KiB average).
const GEAR_MASK: u64 = 0xFFF0_0000_0000_0000;
// Split at entry/exit of identical UTF-8 char runs of at least this length so
// shifted pathological runs (e.g. repeated CJK chars) resync immediately.
const RUN_SPLIT_CHARS: usize = 128;

const GEAR: [u64; 256] = {
    let mut table = [0u64; 256];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut i = 0;
    while i < 256 {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        table[i] = z;
        i += 1;
    }
    table
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ChunkKey {
    raw_hash: u64,
    raw_len: usize,
    prev_hash: u64,
    prev_len: usize,
}

struct OldBlock {
    id: i64,
    pos: i64,
    raw: Vec<u8>,
    key: ChunkKey,
    prev_tail: String,
    used: bool,
}

struct NewBlock<'a> {
    raw: &'a [u8],
    key: ChunkKey,
    prev_tail: String,
}

pub fn init(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS blocks (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             doc INTEGER NOT NULL,
             pos INTEGER NOT NULL,
             raw BLOB NOT NULL,
             hash INTEGER NOT NULL,
             len INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS blocks_doc_pos ON blocks(doc, pos);
         CREATE VIRTUAL TABLE IF NOT EXISTS blocks_fts USING fts5(
             body,
             content='',
             contentless_delete=1,
             tokenize='unicode61'
         );",
    )
}

pub fn remove(c: &Connection, doc: i64) -> Result<()> {
    let mut del_fts = c.prepare_cached(
        "DELETE FROM blocks_fts WHERE rowid IN (SELECT id FROM blocks WHERE doc = ?1)",
    )?;
    del_fts.execute(params![doc])?;
    let mut del_blocks = c.prepare_cached("DELETE FROM blocks WHERE doc = ?1")?;
    del_blocks.execute(params![doc])?;
    Ok(())
}

pub fn update(c: &Connection, doc: i64, raw: &[u8]) -> Result<usize> {
    let mut old_blocks = load_old_blocks(c, doc)?;
    let new_blocks = split_new_blocks(raw);

    let mut new_match: Vec<Option<usize>> = vec![None; new_blocks.len()];

    // Pass 1: preserve exact (pos, raw, prev_tail) matches with zero DB writes.
    let prefix_len = old_blocks.len().min(new_blocks.len());
    for i in 0..prefix_len {
        let old = &old_blocks[i];
        let new = &new_blocks[i];
        if old.pos == i as i64
            && old.key == new.key
            && old.raw.as_slice() == new.raw
            && old.prev_tail == new.prev_tail
        {
            old_blocks[i].used = true;
            new_match[i] = Some(i);
        }
    }

    // Build HashMap queues of remaining old blocks keyed by (raw + prev_tail) signature.
    let mut pool: HashMap<ChunkKey, VecDeque<usize>> = HashMap::new();
    for (idx, old) in old_blocks.iter().enumerate() {
        if !old.used {
            pool.entry(old.key).or_default().push_back(idx);
        }
    }

    // Pass 2: reuse arbitrary unchanged nonadjacent and duplicate chunks in O(1) expected.
    for (ni, new) in new_blocks.iter().enumerate() {
        if new_match[ni].is_some() {
            continue;
        }
        let Some(queue) = pool.get_mut(&new.key) else {
            continue;
        };
        if let Some(qpos) = queue.iter().position(|&oi| {
            let old = &old_blocks[oi];
            old.raw.as_slice() == new.raw && old.prev_tail == new.prev_tail
        }) {
            let oi = queue.remove(qpos).unwrap();
            old_blocks[oi].used = true;
            new_match[ni] = Some(oi);
        }
    }

    // Delete unused old blocks from FTS and blocks table.
    {
        let mut del_fts = c.prepare_cached("DELETE FROM blocks_fts WHERE rowid = ?1")?;
        let mut del_block = c.prepare_cached("DELETE FROM blocks WHERE id = ?1")?;
        for old in &old_blocks {
            if !old.used {
                del_fts.execute(params![old.id])?;
                del_block.execute(params![old.id])?;
            }
        }
    }

    // Update pos for reused blocks whose position changed; leave unchanged pos untouched.
    {
        let mut upd_pos = c.prepare_cached("UPDATE blocks SET pos = ?1 WHERE id = ?2")?;
        for (ni, matched) in new_match.iter().enumerate() {
            if let Some(oi) = *matched {
                let target_pos = ni as i64;
                if old_blocks[oi].pos != target_pos {
                    upd_pos.execute(params![target_pos, old_blocks[oi].id])?;
                }
            }
        }
    }

    // Insert new/changed blocks into blocks and blocks_fts.
    let mut fts_inserts = 0usize;
    {
        let mut ins_block = c.prepare_cached(
            "INSERT INTO blocks (doc, pos, raw, hash, len) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        let mut ins_fts =
            c.prepare_cached("INSERT INTO blocks_fts (rowid, body) VALUES (?1, ?2)")?;
        for (ni, matched) in new_match.iter().enumerate() {
            if matched.is_some() {
                continue;
            }
            let new = &new_blocks[ni];
            ins_block.execute(params![
                doc,
                ni as i64,
                new.raw,
                new.key.raw_hash as i64,
                new.key.raw_len as i64,
            ])?;
            let id = c.last_insert_rowid();
            let text = bytes_to_str_lossy(new.raw);
            let body = format_fts_body(&new.prev_tail, &text);
            ins_fts.execute(params![id, body])?;
            fts_inserts += 1;
        }
    }

    Ok(fts_inserts)
}

fn load_old_blocks(c: &Connection, doc: i64) -> Result<Vec<OldBlock>> {
    let mut stmt = c.prepare_cached(
        "SELECT id, pos, hash, len, raw FROM blocks WHERE doc = ?1 ORDER BY pos ASC",
    )?;
    let mut rows = stmt.query(params![doc])?;
    let mut blocks = Vec::new();
    let mut prev_tail = String::new();

    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let pos: i64 = row.get(1)?;
        let hash: i64 = row.get(2)?;
        let len: i64 = row.get(3)?;
        let raw: Vec<u8> = row.get(4)?;

        let prev_bytes = prev_tail.as_bytes();
        let key = ChunkKey {
            raw_hash: hash as u64,
            raw_len: len.max(0) as usize,
            prev_hash: hash_bytes(prev_bytes),
            prev_len: prev_bytes.len(),
        };

        let text = bytes_to_str_lossy(&raw);
        let next_prev_tail = if text.chars().take(OVERLAP_CHARS).count() < OVERLAP_CHARS {
            tail_chars(&format!("{prev_tail}{text}"), OVERLAP_CHARS).to_owned()
        } else {
            tail_chars(&text, OVERLAP_CHARS).to_owned()
        };

        blocks.push(OldBlock {
            id,
            pos,
            raw,
            key,
            prev_tail,
            used: false,
        });
        prev_tail = next_prev_tail;
    }

    Ok(blocks)
}

fn split_new_blocks(raw: &[u8]) -> Vec<NewBlock<'_>> {
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    let mut in_long_run = false;
    let mut prev_tail = String::new();

    while offset < raw.len() {
        let (cut, next_in_long_run) = find_chunk_end(&raw[offset..], in_long_run);
        debug_assert!(cut > 0);
        let slice = &raw[offset..offset + cut];
        let prev_bytes = prev_tail.as_bytes();
        let key = ChunkKey {
            raw_hash: hash_bytes(slice),
            raw_len: slice.len(),
            prev_hash: hash_bytes(prev_bytes),
            prev_len: prev_bytes.len(),
        };

        let text = bytes_to_str_lossy(slice);
        let next_prev_tail = if text.chars().take(OVERLAP_CHARS).count() < OVERLAP_CHARS {
            tail_chars(&format!("{prev_tail}{text}"), OVERLAP_CHARS).to_owned()
        } else {
            tail_chars(&text, OVERLAP_CHARS).to_owned()
        };

        blocks.push(NewBlock {
            raw: slice,
            key,
            prev_tail,
        });

        prev_tail = next_prev_tail;
        offset += cut;
        in_long_run = next_in_long_run;
    }

    blocks
}

#[inline]
fn is_utf8_cont(b: u8) -> bool {
    (b & 0b1100_0000) == 0b1000_0000
}

#[inline]
fn utf8_char_len(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let b0 = bytes[0];
    let want = if b0 < 0x80 {
        1
    } else if (b0 & 0xE0) == 0xC0 {
        2
    } else if (b0 & 0xF0) == 0xE0 {
        3
    } else if (b0 & 0xF8) == 0xF0 {
        4
    } else {
        1
    };
    if want > bytes.len() {
        return 1;
    }
    for &b in &bytes[1..want] {
        if !is_utf8_cont(b) {
            return 1;
        }
    }
    want
}

#[inline]
fn backup_utf8(buf: &[u8], start: usize, floor: usize) -> usize {
    let mut cut = start.min(buf.len());
    while cut > floor && is_utf8_cont(buf[cut]) {
        cut -= 1;
    }
    if cut < buf.len() && !is_utf8_cont(buf[cut]) {
        cut
    } else {
        start.min(buf.len())
    }
}

/// Returns `(chunk_len, next_in_long_run)`.
fn find_chunk_end(buf: &[u8], in_long_run: bool) -> (usize, bool) {
    let len = buf.len();
    if len == 0 {
        return (0, false);
    }

    if in_long_run {
        let cl = utf8_char_len(buf);
        let ch = &buf[..cl];
        let mut pos = cl;
        while pos + cl <= len && pos + cl <= MAX_CHUNK && &buf[pos..pos + cl] == ch {
            pos += cl;
        }
        let still_in_run = pos + cl <= len && &buf[pos..pos + cl] == ch;
        return (pos, still_in_run);
    }

    let limit = len.min(MAX_CHUNK);
    let mut i = 0usize;
    let mut run_start = 0usize;
    let mut run_char_len = 0usize;
    let mut run_count = 0usize;

    let mut gear_h: u64 = 0;
    let warm_start = MIN_CHUNK.saturating_sub(GEAR_WARMUP);
    let mut gear_pos = warm_start;
    // For periodic data without natural cuts, choose a content anchor in the
    // last 4 KiB. A fixed cap alone rotates every downstream chunk after insertion.
    let mut fallback = (u64::MAX, 0usize);

    while i < limit {
        let cl = utf8_char_len(&buf[i..]);
        let ch = &buf[i..i + cl];

        if run_count > 0 && cl == run_char_len && ch == &buf[run_start..run_start + run_char_len] {
            run_count += 1;
            if run_count == RUN_SPLIT_CHARS {
                if run_start > 0 {
                    return (run_start, false);
                }
                let mut pos = i + cl;
                while pos + cl <= len && pos + cl <= MAX_CHUNK && &buf[pos..pos + cl] == ch {
                    pos += cl;
                }
                let still_in_run = pos + cl <= len && &buf[pos..pos + cl] == ch;
                return (pos, still_in_run);
            }
        } else {
            run_start = i;
            run_char_len = cl;
            run_count = 1;
        }

        let char_end = i + cl;
        if len > MIN_CHUNK && char_end > warm_start {
            while gear_pos < char_end && gear_pos < limit {
                gear_h = gear_h
                    .wrapping_shl(1)
                    .wrapping_add(GEAR[buf[gear_pos] as usize]);
                gear_pos += 1;
                if gear_pos >= MIN_CHUNK && (gear_h & GEAR_MASK) == 0 {
                    let mut cut = gear_pos;
                    while cut < len && is_utf8_cont(buf[cut]) {
                        cut += 1;
                    }
                    if cut <= MAX_CHUNK {
                        return (cut, false);
                    }
                    return (backup_utf8(buf, MAX_CHUNK, MIN_CHUNK), false);
                }
            }
        }

        if (MAX_CHUNK - 4096..=limit).contains(&char_end) && gear_h < fallback.0 {
            fallback = (gear_h, char_end);
        }
        i = char_end;
    }

    if len <= MAX_CHUNK {
        return (len, false);
    }

    if fallback.1 != 0 {
        return (fallback.1, false);
    }
    (backup_utf8(buf, MAX_CHUNK, MIN_CHUNK), false)
}

#[inline]
fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    h
}

#[inline]
fn bytes_to_str_lossy(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

fn tail_chars(text: &str, max_chars: usize) -> &str {
    if max_chars == 0 || text.is_empty() {
        return "";
    }
    match text.char_indices().rev().nth(max_chars - 1) {
        Some((idx, _)) => &text[idx..],
        None => text,
    }
}

fn format_fts_body(prev_tail: &str, text: &str) -> String {
    let mut combined = String::with_capacity(prev_tail.len() + text.len());
    combined.push_str(prev_tail);
    combined.push_str(text);
    super::normalize_han(&combined)
}
