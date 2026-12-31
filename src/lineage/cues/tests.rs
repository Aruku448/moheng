use super::super::store::test_catalog;
use super::*;
use std::{fs, path::PathBuf};
use tempfile::TempDir;

// Each test owns both the registered roots and their cache. A media file only
// needs an identity here. Decoding is covered by the libmpv tests.
fn group(text: &str, media: &[&str]) -> (TempDir, Catalog) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Board");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("film.md"), text).unwrap();
    for file in media {
        fs::write(root.join(file), file).unwrap();
    }
    let catalog = test_catalog(dir.path(), &[root.display().to_string()]);
    (dir, catalog)
}

fn canvas(c: &Catalog, path: &str) -> Neighborhood {
    Neighborhood::from_catalog(c, Focus::new(path.into())).unwrap()
}

#[test]
fn reader_click_and_media_clock_resolve_the_same_versioned_fragment() {
    let script = "# 试映\r\n\r\n[视频](film.mp4)\r\n\r\n00:01.250 至 00:03 采用了[镜头](shot.md)。\r\n\r\n00:02 至 00:04 叠化\r\n\r\n00:04.500 起 黑屏";
    let (tmp, c) = group(script, &["film.mp4", "shot.md"]);
    let file = tmp.path().join("Board/film.md");
    let path = file.to_str().unwrap();
    let hash = blake3::hash(script.as_bytes()).to_hex();
    let at = script.find("00:01.250").unwrap();
    let focus = reader_focus(&c, path, &hash, at).unwrap();
    assert!(reader_focus(&c, path, &hash, script.find("00:03").unwrap() + 3).unwrap() == focus);
    assert!(reader_focus(&c, path, &hash, script.find("镜头").unwrap()).is_err());
    assert!(reader_focus(&c, path, "another revision", at).is_err());
    let board = Neighborhood::from_catalog(&c, focus.clone()).unwrap();
    assert_eq!(focus.expected_file.as_ref(), Some(&board.identity.file_id));
    let cue = board.cue().unwrap();
    assert_eq!((cue.line, cue.start, cue.end), (5, 1250, Some(3000)));
    assert!(cue.unambiguous());
    assert_eq!(cue.targets.files[0].path, "Board/film.mp4");
    assert!(cue.basis.as_deref().unwrap().contains("镜头"));
    let evidence = &board
        .inputs
        .iter()
        .find(|b| b.target.path == "Board/shot.md")
        .unwrap()
        .evidence[0];
    assert!(cue.evidence() == Request::Proof(evidence.key.clone()));
    let movie = canvas(&c, "Board/film.mp4");
    let hits = |ms| {
        movie
            .timeline
            .for_media(&movie.identity.file_id, None)
            .filter(|cue| cue.covers(ms))
            .map(|cue| cue.line)
            .collect::<Vec<_>>()
    };
    assert!(hits(1249).is_empty());
    assert_eq!(hits(1250), [5]);
    assert_eq!(hits(2000), [5, 7]);
    assert_eq!(hits(3000), [7]);
    assert!(hits(4000).is_empty());
    assert_eq!(hits(4500), [9]);
    assert!(hits(4501).is_empty());
    let reverse = movie
        .timeline
        .for_fragment(focus.fragment.as_deref())
        .unwrap();
    assert!(reverse.focus == focus && reverse.evidence() == cue.evidence());
    let plain = &movie.timeline.items[1];
    assert!(plain.evidence() == Request::Slice(plain.focus.clone()));
    assert!(
        serde_json::to_value(&board)
            .unwrap()
            .get("timeline")
            .is_none()
    );
}

#[test]
fn row_audio_wins_over_header_even_when_the_row_file_is_missing() {
    let (_tmp, c) = group(
        "[视频](film.mp4)\n\n00:01 至 00:02 [音频](take%201.flac)\n\n00:02 至 00:03 [音频](missing.flac)\n\n00:03 至 00:04 采用了[配乐](score.wav)。",
        &["film.mp4", "take 1.flac", "score.wav"],
    );
    let board = canvas(&c, "Board/film.md");
    let [audio, missing, movie] = board.timeline.items.as_slice() else {
        panic!("three timed rows expected")
    };
    assert_eq!(audio.targets.files[0].path, "Board/take 1.flac");
    assert!(missing.targets.unavailable && missing.targets.files.is_empty());
    assert_eq!(movie.targets.files[0].path, "Board/film.mp4");
    assert!(movie.basis.as_deref().unwrap().contains("配乐"));
    for (path, cue) in [("Board/film.mp4", movie), ("Board/take 1.flac", audio)] {
        let reverse = canvas(&c, path);
        assert_eq!(reverse.timeline.items.len(), 1);
        assert!(reverse.timeline.items[0].focus == cue.focus);
    }
    assert!(canvas(&c, "Board/score.wav").timeline.items.is_empty());
}

#[test]
fn same_stem_remote_mention_and_adopted_audio_never_imply_playback() {
    let (_tmp, c) = group(
        "# film\n\n[试听](https://example.invalid/film.mp4)\n\n00:01 至 00:03 采用了[旁白](/outside/voice.wav)。\n\n00:04 起 film.mp4",
        &["film.mp4", "voice.wav"],
    );
    let board = canvas(&c, "Board/film.md");
    assert_eq!(board.timeline.items.len(), 2);
    assert!(
        board
            .timeline
            .items
            .iter()
            .all(|cue| cue.targets.files.is_empty())
    );
    assert!(matches!(
        board.timeline.items[0].evidence(),
        Request::Proof(_)
    ));
    assert!(
        Timeline::reverse(&c, &Media::list(&c, "Board"))
            .items
            .is_empty()
    );
}

#[test]
fn ambiguous_or_incomplete_candidates_require_a_choice_for_each_cue() {
    let (_tmp, c) = group(
        "[视频](film.mp4) · [视频](edit.mp4)\n\n00:01 至 00:02 对照\n\n00:03 至 00:04 [A](film.mp4) · [B](missing.mp4)",
        &["film.mp4", "edit.mp4"],
    );
    let board = canvas(&c, "Board/film.md");
    let [many, one] = board.timeline.items.as_slice() else {
        panic!("two timed rows expected")
    };
    assert_eq!(many.targets.files.len(), 2);
    assert!(!many.unambiguous());
    assert_eq!(one.targets.files.len(), 1);
    assert!(one.targets.unavailable && !one.unambiguous());
    let id = &one.targets.files[0].file_id;
    assert_eq!(board.timeline.for_media(id, None).count(), 0);
    assert_eq!(
        board
            .timeline
            .for_media(id, many.focus.fragment.as_deref())
            .count(),
        1
    );
    assert!(canvas(&c, "Board/film.mp4").timeline.items.is_empty());
}

#[test]
fn stale_script_or_reused_media_path_cannot_play_a_different_file() {
    let (tmp, c) = group("[视频](film.mp4)\n\n00:01 至 00:02 窗前", &["film.mp4"]);
    let board = canvas(&c, "Board/film.md");
    let first = &board.timeline.items[0];
    let media = &first.targets.files[0];
    assert!(media.open().is_ok());
    let root = tmp.path().join("Board");
    fs::write(
        root.join("film.md"),
        "[视频](film.mp4)\n\n00:03 至 00:04 新稿",
    )
    .unwrap();
    assert!(media.open().is_err());
    let next = test_catalog(tmp.path(), &[]);
    assert!(Neighborhood::from_catalog(&next, first.focus.clone()).is_err());
    let updated = canvas(&next, "Board/film.md");
    let fresh = &updated.timeline.items[0].targets.files[0];
    let mut wrong_fragment = updated.timeline.items[0].focus.clone();
    wrong_fragment.fragment = first.focus.fragment.clone();
    assert!(Neighborhood::from_catalog(&next, wrong_fragment).is_err());
    let mut wrong = updated.timeline.items[0].focus.clone();
    wrong.expected_file = Some("unrelated file".into());
    assert!(Neighborhood::from_catalog(&next, wrong).is_err());
    fs::rename(root.join("film.mp4"), root.join("moved.mp4")).unwrap();
    assert!(fresh.open().is_err());
    let moved = test_catalog(tmp.path(), &[]);
    let after = canvas(&moved, "Board/moved.mp4");
    assert_eq!(after.timeline.items[0].start, 3000);
    assert_eq!(after.identity.file_id, fresh.file_id);
    fs::write(root.join("film.mp4"), "replacement").unwrap();
    let reused = test_catalog(tmp.path(), &[]);
    let script = canvas(&reused, "Board/film.md");
    assert!(!script.timeline.items[0].unambiguous());
    assert!(script.timeline.items[0].targets.files.is_empty());
    assert!(canvas(&reused, "Board/film.mp4").timeline.items.is_empty());
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT with the local v14 frozen corpus"]
fn frozen_kairo_keeps_the_shot_evidence_without_inventing_media() {
    let snapshot = PathBuf::from(std::env::var_os("MOHENG_V14_SNAPSHOT").unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let c = test_catalog(
        tmp.path(),
        &["Kairo", "Arualis", "NextKDE"].map(|p| snapshot.join(p).display().to_string()),
    );
    let file = snapshot.join("Kairo/finale-v01.md");
    let raw = fs::read_to_string(&file).unwrap();
    let hash = blake3::hash(raw.as_bytes()).to_hex();
    let focus = reader_focus(
        &c,
        file.to_str().unwrap(),
        &hash,
        raw.find("04:09.50").unwrap(),
    )
    .unwrap();
    let board = Neighborhood::from_catalog(&c, focus).unwrap();
    let cue = board.cue().unwrap();
    assert_eq!((cue.line, cue.start, cue.end), (20, 249_500, Some(280_000)));
    assert!(cue.targets.files.is_empty() && cue.targets.unavailable);
    let shot = board
        .inputs
        .iter()
        .find(|b| b.target.version_label == "V04")
        .unwrap();
    assert!(cue.evidence() == Request::Proof(shot.evidence[0].key.clone()));
    assert!(cue.basis.as_deref().unwrap().contains("第 20 镜"));
}

#[test]
fn a_remote_alternative_must_not_silently_select_the_local_file() {
    for script in [
        "[视频](film.mp4) · [音频](https://example.invalid/remote.flac)\n\n00:01 至 00:02 试映",
        "[视频](film.mp4)\n\n[音频](https://example.invalid/remote.flac)\n\n00:01 至 00:02 试映",
        "[视频](film.mp4)\n\n00:01 至 00:02 [音频](https://example.invalid/remote.flac)",
    ] {
        let (_tmp, c) = group(script, &["film.mp4", "remote.flac"]);
        let board = canvas(&c, "Board/film.md");
        let cue = &board.timeline.items[0];
        assert!(!cue.unambiguous(), "{script}");
        assert!(cue.targets.files.iter().all(|m| m.path == "Board/film.mp4"));
        assert!(canvas(&c, "Board/film.mp4").timeline.items.is_empty());
        assert!(canvas(&c, "Board/remote.flac").timeline.items.is_empty());
    }
}

#[test]
fn the_linked_project_wins_over_a_same_name_local_recording() {
    let tmp = tempfile::tempdir().unwrap();
    let roots = ["Cut", "Sound"].map(|name| {
        let root = tmp.path().join(name);
        fs::create_dir(&root).unwrap();
        fs::write(root.join("mix.flac"), name).unwrap();
        root.display().to_string()
    });
    fs::write(
        tmp.path().join("Cut/log.md"),
        "[音频](../Sound/mix.flac)\n\n00:04.20 至 00:07 前奏",
    )
    .unwrap();
    let c = test_catalog(tmp.path(), &roots);
    let board = canvas(&c, "Cut/log.md");
    let cue = &board.timeline.items[0];
    assert!(cue.unambiguous());
    assert_eq!(cue.targets.files[0].path, "Sound/mix.flac");
    assert!(canvas(&c, "Cut/mix.flac").timeline.items.is_empty());
    let remote = canvas(&c, "Sound/mix.flac");
    assert!(remote.timeline.items[0].focus == cue.focus);
}

#[test]
fn only_visible_source_times_bind_in_both_directions() {
    let text = "[视频](film.mp4)\n\n时长 00:20\n\n![00:01](cover.jpg)\n\n[00:02](notes.md)\n\n`00:03`\n\n00:04 与 00:05\n\n[00:06](film.mp4)\n\n| 时段 | 处理 |\n|---|---|\n| 00:07 至 00:10 | 00:08 过渡 |";
    let (_tmp, c) = group(text, &["film.mp4"]);
    let hits = fragment::time_marks(text);
    let notes = canvas(&c, "Board/film.md");
    let film = canvas(&c, "Board/film.mp4");
    assert_eq!(hits.len(), 2);
    assert_eq!(notes.timeline.items.len(), 2);
    assert_eq!(film.timeline.items.len(), 2);
    for (i, ms) in [6000, 7000].into_iter().enumerate() {
        let cue = &film.timeline.items[i];
        assert_eq!(cue.start, ms);
        assert!(cue.focus == notes.timeline.items[i].focus);
        assert!(
            notes
                .fragments
                .iter()
                .any(|f| f.clock == Some(hits[i]) && f.start_ms == Some(ms))
        );
    }
}

#[test]
fn different_scripts_for_one_cut_are_available_from_either_entry_point() {
    let tmp = tempfile::tempdir().unwrap();
    let roots = ["Edit", "Notes"].map(|name| {
        let root = tmp.path().join(name);
        fs::create_dir(&root).unwrap();
        root.display().to_string()
    });
    fs::write(tmp.path().join("Edit/clip.mp4"), "file").unwrap();
    fs::write(
        tmp.path().join("Edit/cut.md"),
        "[成片](clip.mp4)\n\n00:01 至 00:08 片头",
    )
    .unwrap();
    fs::write(
        tmp.path().join("Notes/log.md"),
        "视频：[放映版](../Edit/clip.mp4)\n\n00:04 至 00:06 亮度",
    )
    .unwrap();
    let c = test_catalog(tmp.path(), &roots);
    let script = canvas(&c, "Edit/cut.md");
    let origin = &script.timeline.items[0];
    let clip = Neighborhood::from_catalog(&c, origin.focus.clone()).unwrap();
    let movie = canvas(&c, "Edit/clip.mp4");
    for book in [&clip.timeline, &movie.timeline] {
        let paths = book
            .for_media(&movie.identity.file_id, None)
            .filter(|q| q.covers(4100))
            .map(|q| q.focus.subject.as_str())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["Edit/cut.md", "Notes/log.md"]);
    }
    assert!(clip.cue().unwrap().focus == origin.focus);
}

#[test]
fn prose_is_not_a_declaration_and_unlabelled_editions_need_a_choice() {
    let (_tmp, c) = group("[旧版](old.mp4) 有一处问题。\n\n00:01 开头", &["old.mp4"]);
    assert!(
        canvas(&c, "Board/film.md").timeline.items[0]
            .targets
            .files
            .is_empty()
    );
    let (_tmp, c) = group(
        "[版本一](one.mp4) · [版本二](two.mp4)\n\n00:01 开头",
        &["one.mp4", "two.mp4"],
    );
    let script = canvas(&c, "Board/film.md");
    let cue = &script.timeline.items[0];
    assert!(!cue.unambiguous());
    assert_eq!(cue.targets.files.len(), 2);
}
