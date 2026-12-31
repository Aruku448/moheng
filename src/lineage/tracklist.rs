//! Project-local track metadata. A heading points to a note, never to presumed
//! audio. In particular an adjacent transition clip is not the original track.
use super::{Catalog, Focus, Request, fragment, identity};
use serde::Serialize;

#[derive(Serialize)]
pub struct Track {
    pub disc: u16,
    pub number: u16,
    pub title: String,
    pub duration: String,
    pub source: String,
    pub fragment: String,
    file_id: String,
}

impl Track {
    pub fn canvas(&self) -> Request {
        Request::Canvas(Focus {
            expected_file: Some(self.file_id.clone()),
            fragment: Some(self.fragment.clone()),
            ..Focus::new(self.source.clone())
        })
    }
}

fn entry(heading: &str, lead: &str) -> Option<(u16, u16, String, String)> {
    let (number, title) = heading.strip_prefix('D')?.split_once(char::is_whitespace)?;
    let (disc, track) = number.split_once('·')?;
    let disc = disc.parse().ok()?;
    let track = track.parse().ok()?;
    let title = title.trim();
    let duration = lead.rsplit_once("曲长")?.1.trim();
    let (minutes, seconds) = duration.split_once(':')?;
    if disc == 0
        || track == 0
        || title.is_empty()
        || !(1..=3).contains(&minutes.len())
        || seconds.len() != 2
        || !minutes
            .bytes()
            .chain(seconds.bytes())
            .all(|b| b.is_ascii_digit())
        || seconds.parse::<u8>().ok()? >= 60
    {
        return None;
    }
    Some((disc, track, title.to_owned(), duration.to_owned()))
}

pub(super) fn read(c: &Catalog, project: &str) -> Vec<Track> {
    let path = format!("{project}/tracks.md");
    if !c.items.contains_key(&path) {
        return vec![];
    }
    let id = identity::identify(c, &path);
    let Ok(sections) = fragment::fragments(c, &path, &id.file_id, &id.version_id) else {
        return vec![];
    };
    sections
        .into_iter()
        .filter(|s| s.kind == "section")
        .filter_map(|s| {
            let (disc, number, title, duration) = entry(&s.title, &s.preview)?;
            Some(Track {
                disc,
                number,
                title,
                duration,
                file_id: s.file_id,
                fragment: s.id,
                source: path.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn show_only_track_number_title_and_duration() {
        let row = entry("D2·08　灯光", "排练备注 · 全专 75:38 起，曲长 3:08").unwrap();
        assert_eq!(row, (2, 8, "灯光".into(), "3:08".into()));
        assert!(entry("D1·01　灯光", "曲长 3:08，制作记录").is_none());
        assert!(entry("D1·01　灯光", "曲长 3:90").is_none());
        assert!(entry("## 幕后", "曲长 3:08").is_none());
    }
}
