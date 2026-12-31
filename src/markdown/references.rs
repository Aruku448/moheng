//! Definitions belong to the whole document, even when the reader lays out
//! only a small window. All inline spans still refer to the unmodified source.
use std::{borrow::Cow, collections::HashMap, ops::Range};

use pulldown_cmark::Parser;

#[derive(Default)]
pub(crate) struct References {
    destinations: HashMap<String, String>,
    definitions: Vec<Range<usize>>,
}

impl References {
    pub(crate) fn new(source: &str) -> Self {
        let mut refs = Self::default();
        if !source.contains("]:") {
            return refs;
        }
        // The block pass understands fenced code, escaped URLs and multiline
        // definitions. We don't collect events or retain an AST for the document.
        let parser = Parser::new(source);
        for (label, def) in parser.reference_definitions().iter() {
            refs.destinations
                .insert(label.to_lowercase(), def.dest.to_string());
            refs.definitions.push(def.span.clone());
        }
        refs.definitions.sort_unstable_by_key(|range| range.start);
        refs
    }

    pub(super) fn is_definition(&self, range: Range<usize>) -> bool {
        // A large group of definitions can be split midway through a URL.
        let next = self
            .definitions
            .partition_point(|def| def.end <= range.start);
        self.definitions
            .get(next)
            .is_some_and(|def| def.start < range.end)
    }

    /// Keep the scrollbar from reserving pages for definition-only chunks.
    /// Only the height estimate can discard bytes. Parsing keeps source offsets.
    pub(crate) fn visible_for_estimate<'a>(
        &self,
        chunk: &'a str,
        mut offset: usize,
    ) -> Cow<'a, str> {
        if !self.is_definition(offset..offset + chunk.len()) {
            return Cow::Borrowed(chunk);
        }
        let mut visible = String::new();
        for line in chunk.split_inclusive('\n') {
            let end = offset + line.len();
            if !self.is_definition(offset..end) {
                visible.push_str(line);
            }
            offset = end;
        }
        if visible.trim().is_empty() {
            visible.clear();
        }
        Cow::Owned(visible)
    }

    pub(super) fn destination(&self, id: &str) -> Option<&str> {
        let key = id
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        self.destinations.get(&key).map(String::as_str)
    }
}
