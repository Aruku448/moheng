//! Project mentions adapted from 墨衡索引实验/v14/lineage/lineage.rs.
//! Keep the observed line separate from the direction it describes.
use super::{
    code, markdown,
    store::{Root, extension},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Here,
    Local(String),
    Named(String),
    Project(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Adopted,
    Basis,
    Generated,
    Write,
    Read,
    Embed,
    Reference,
    Mention,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Adopted => "文档记录采用",
            Self::Basis => "文档注明依据",
            Self::Generated => "文件声明生成自",
            Self::Write => "代码声明写入",
            Self::Read => "代码引用输入",
            Self::Embed => "文档嵌入",
            Self::Reference => "普通链接",
            Self::Mention => "项目提及",
        }
    }
    pub fn clue(self) -> bool {
        matches!(self, Self::Reference | Self::Mention)
    }
}

/// Claims on both links of the same clause are checked together once
/// the scanned directory editions and historical names are available.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Merge {
    pub start: usize,
    pub source: Option<u32>,
    pub result: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fact {
    pub from: Target,
    pub to: Target,
    pub kind: Kind,
    pub line: usize,
    pub quote: String,
    pub truncated: bool,
    pub label: Option<String>,
    /// Only a part explicitly attributed to this link in the source text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contribution: Option<String>,
    // An unlinked edition number is not a path. Resolve only against the
    // current guide's confirmed family, after the whole catalog is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_edition: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<Merge>,
    #[serde(default)]
    pub evidence_span: Option<[usize; 2]>,
    #[serde(default)]
    pub from_anchor: Option<String>,
    #[serde(default)]
    pub to_anchor: Option<String>,
}
impl Fact {
    pub fn new(from: Target, to: Target, kind: Kind, line: usize, quote: &str) -> Self {
        let end = quote
            .char_indices()
            .nth(350)
            .map_or(quote.len(), |(i, _)| i);
        Self {
            from,
            to,
            kind,
            line,
            quote: quote[..end].to_owned(),
            truncated: end < quote.len(),
            label: None,
            contribution: None,
            from_edition: None,
            merge: None,
            evidence_span: None,
            from_anchor: None,
            to_anchor: None,
        }
    }
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn contains_mention(haystack: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let start_word = name.chars().next().is_some_and(word);
    let end_word = name.chars().next_back().is_some_and(word);
    haystack.match_indices(name).any(|(i, _)| {
        (!start_word || !haystack[..i].chars().next_back().is_some_and(word))
            && (!end_word || !haystack[i + name.len()..].chars().next().is_some_and(word))
    })
}

pub fn facts(roots: &[Root], owner: &str, path: &Path, text: &str) -> Vec<Fact> {
    let mut rows = match extension(path).as_str() {
        "md" | "markdown" => markdown::facts(text),
        _ => code::facts(roots, path, text),
    };
    let targets: Vec<_> = roots
        .iter()
        .filter(|r| r.name != owner)
        .flat_map(|r| r.aliases.iter().map(move |a| (&r.name, a)))
        .filter(|(_, alias)| roots.iter().filter(|r| r.aliases.contains(alias)).count() == 1)
        .collect();
    if !targets.is_empty() {
        for (i, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            for &(project, alias) in &targets {
                if contains_mention(&lower, alias) {
                    rows.push(Fact::new(
                        Target::Project(project.clone()),
                        Target::Here,
                        Kind::Mention,
                        i + 1,
                        line,
                    ));
                }
            }
        }
    }
    rows.into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mentions_are_bounded_and_deduplicated() {
        let roots = vec![Root {
            name: "B".into(),
            aliases: vec!["proj_b".into(), "beta".into()],
            dir: "/B".into(),
        }];
        let found = facts(
            &roots,
            "A",
            Path::new("a.txt"),
            "proj_beta\nPROJ_B beta\nmy_proj_b\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, 2);
    }
}
