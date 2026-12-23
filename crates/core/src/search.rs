use std::collections::HashMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::event::ItemKind;
use crate::store::ThreadStore;
use crate::thread::{Sections, ThreadId, ThreadMeta};

const EXCERPT_LEAD_CHARS: usize = 16;
const EXCERPT_TAIL_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    words: Vec<String>,
}

impl Query {
    pub fn parse(text: &str) -> Option<Self> {
        let words: Vec<String> = text.split_whitespace().map(fold_case).collect();
        (!words.is_empty()).then_some(Self { words })
    }

    pub fn matches(&self, text: &str) -> bool {
        let text = fold_case(text);
        self.words.iter().all(|word| text.contains(word))
    }

    fn longest_word(&self) -> &str {
        self.words
            .iter()
            .max_by_key(|word| word.chars().count())
            .map(String::as_str)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt {
    pub item_id: String,
    pub text: String,
    pub marks: Vec<Range<usize>>,
}

impl Excerpt {
    fn new(item_id: &str, message: &str, query: &Query) -> Self {
        let at = Folded::of(message)
            .find_all(query.longest_word())
            .next()
            .map_or(0, |found| found.start);
        let lead = message[..at]
            .char_indices()
            .rev()
            .take(EXCERPT_LEAD_CHARS)
            .last()
            .map_or(at, |(index, _)| index);
        let start = match lead {
            0 => 0,
            _ => message[lead..at]
                .find(char::is_whitespace)
                .map_or(lead, |space| lead + space),
        };
        let end = message[at..]
            .char_indices()
            .nth(EXCERPT_TAIL_CHARS)
            .map_or(message.len(), |(index, _)| at + index);

        let words: Vec<&str> = message[start..end].split_whitespace().collect();
        let mut text = words.join(" ");
        if !message[..start].trim().is_empty() {
            text.insert(0, '…');
        }
        if !message[end..].trim().is_empty() {
            text.push('…');
        }
        Self {
            item_id: item_id.to_owned(),
            marks: marks(&text, query),
            text,
        }
    }
}

fn marks(text: &str, query: &Query) -> Vec<Range<usize>> {
    let folded = Folded::of(text);
    let mut found: Vec<Range<usize>> = query
        .words
        .iter()
        .flat_map(|word| folded.find_all(word))
        .collect();
    found.sort_by_key(|range| range.start);
    let mut marks: Vec<Range<usize>> = Vec::new();
    for range in found {
        match marks.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => marks.push(range),
        }
    }
    marks
}

fn fold_case(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

struct Folded {
    text: String,
    sources: Vec<Range<usize>>,
}

impl Folded {
    fn of(original: &str) -> Self {
        let mut text = String::with_capacity(original.len());
        let mut sources = Vec::with_capacity(original.len());
        for (index, char) in original.char_indices() {
            text.extend(char.to_lowercase());
            sources.resize(text.len(), index..index + char.len_utf8());
        }
        Self { text, sources }
    }

    fn find_all(&self, word: &str) -> impl Iterator<Item = Range<usize>> {
        self.text.match_indices(word).filter_map(|(at, found)| {
            let first = self.sources.get(at)?;
            let last = self.sources.get((at + found.len()).checked_sub(1)?)?;
            Some(first.start..last.end)
        })
    }
}

struct Message {
    item_id: String,
    text: String,
}

struct Log {
    len: u64,
    messages: Vec<Message>,
}

pub struct MessageSearch {
    store: ThreadStore,
    logs: HashMap<ThreadId, Log>,
}

impl MessageSearch {
    pub fn new(store: ThreadStore) -> Self {
        Self {
            store,
            logs: HashMap::new(),
        }
    }

    pub fn find(&mut self, chats: &[ThreadId], query: &Query) -> HashMap<ThreadId, Excerpt> {
        chats
            .iter()
            .filter_map(|id| {
                let message = self
                    .messages(id)
                    .iter()
                    .rfind(|message| query.matches(&message.text))?;
                let excerpt = Excerpt::new(&message.item_id, &message.text, query);
                Some((id.clone(), excerpt))
            })
            .collect()
    }

    fn messages(&mut self, id: &ThreadId) -> &[Message] {
        let len = self.store.log_len(id);
        if self.logs.get(id).is_none_or(|log| log.len != len) {
            let messages =
                self.store
                    .load_items(id)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|item| match item.kind {
                        ItemKind::UserMessage { text, .. }
                        | ItemKind::AssistantMessage { text } => Some(Message {
                            item_id: item.id,
                            text,
                        }),
                        _ => None,
                    })
                    .collect();
            self.logs.insert(id.clone(), Log { len, messages });
        }
        self.logs
            .get(id)
            .map(|log| log.messages.as_slice())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Match<'a> {
    pub meta: &'a ThreadMeta,
    pub excerpt: Option<&'a Excerpt>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Matches<'a> {
    pub open: Vec<Match<'a>>,
    pub snoozed: Vec<Match<'a>>,
    pub completed: Vec<Match<'a>>,
}

impl<'a> Matches<'a> {
    pub fn of(
        threads: &'a [ThreadMeta],
        query: &Query,
        excerpts: &'a HashMap<ThreadId, Excerpt>,
        now: u64,
    ) -> Self {
        let matching = |chats: Vec<&'a ThreadMeta>| {
            let (named, others): (Vec<_>, Vec<_>) = chats
                .into_iter()
                .partition(|meta| query.matches(&meta.title));
            let named = named.into_iter().map(|meta| Match {
                meta,
                excerpt: None,
            });
            let mentioned = others.into_iter().filter_map(|meta| {
                Some(Match {
                    meta,
                    excerpt: Some(excerpts.get(&meta.id)?),
                })
            });
            named.chain(mentioned).collect()
        };
        let sections = Sections::of(threads, now, |_| false);
        Self {
            open: matching(sections.ready),
            snoozed: matching(sections.snoozed),
            completed: matching(sections.completed),
        }
    }

    pub fn len(&self) -> usize {
        self.open.len() + self.snoozed.len() + self.completed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, index: usize) -> Option<&Match<'a>> {
        self.open
            .iter()
            .chain(&self.snoozed)
            .chain(&self.completed)
            .nth(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Item, ToolStatus};
    use crate::harness::HarnessId;
    use crate::snooze::Snooze;

    fn query(text: &str) -> Query {
        Query::parse(text).unwrap()
    }

    fn marked(excerpt: &Excerpt) -> Vec<&str> {
        excerpt
            .marks
            .iter()
            .map(|range| &excerpt.text[range.clone()])
            .collect()
    }

    fn chat(title: &str, completed_at: Option<u64>) -> ThreadMeta {
        ThreadMeta {
            completed_at,
            ..ThreadMeta::new(
                ThreadId::generate(),
                title,
                HarnessId::new("replay"),
                "/tmp/x".into(),
            )
        }
    }

    fn item(id: &str, kind: ItemKind) -> Item {
        Item {
            id: id.into(),
            kind,
        }
    }

    fn said(id: &str, text: &str) -> Item {
        item(
            id,
            ItemKind::UserMessage {
                text: text.into(),
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: None,
            },
        )
    }

    fn replied(id: &str, text: &str) -> Item {
        item(id, ItemKind::AssistantMessage { text: text.into() })
    }

    #[test]
    fn a_blank_query_is_no_query() {
        assert_eq!(Query::parse(" \n "), None);
    }

    #[test]
    fn every_word_must_appear_in_any_order_and_case() {
        let query = query("Build FIX");
        assert!(query.matches("Fix the build"));
        assert!(!query.matches("Fix the tests"));
    }

    #[test]
    fn an_excerpt_starts_near_the_match_on_one_line() {
        let message = "The first paragraph says very little.\n\nThen the parser\n  drops the last token of the file.";
        let excerpt = Excerpt::new("m", message, &query("last drops"));
        assert_eq!(
            excerpt.text,
            "…the parser drops the last token of the file."
        );
        assert_eq!(marked(&excerpt), ["drops", "last"]);
    }

    #[test]
    fn a_long_message_is_cut_on_both_sides() {
        let message = format!("{} needle {}", "before ".repeat(50), "after ".repeat(50));
        let excerpt = Excerpt::new("m", &message, &query("needle"));
        assert!(excerpt.text.starts_with("…before"), "{}", excerpt.text);
        assert!(excerpt.text.ends_with('…'));
        assert!(excerpt.text.chars().count() < 150);
        assert_eq!(marked(&excerpt), ["needle"]);
    }

    #[test]
    fn marks_fall_on_the_original_letters_when_lower_case_is_longer() {
        let excerpt = Excerpt::new("m", "İİİ ÉCOLE", &query("école"));
        assert_eq!(marked(&excerpt), ["ÉCOLE"]);
        let excerpt = Excerpt::new("m", "Aİ", &query("ai"));
        assert_eq!(marked(&excerpt), ["Aİ"]);
    }

    #[test]
    fn overlapping_words_make_one_mark() {
        let excerpt = Excerpt::new("m", "a rebuild", &query("rebu build"));
        assert_eq!(marked(&excerpt), ["rebuild"]);
    }

    #[test]
    fn messages_are_searched_and_steps_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let meta = chat("Chat", None);
        store.save_meta(&meta).unwrap();
        for item in [
            said("1", "where is the lantern"),
            replied("2", "The lantern is on the shelf"),
            item(
                "3",
                ItemKind::ToolCall {
                    name: "Read".into(),
                    input: "secret-path".into(),
                    description: None,
                    output: Some("lantern".into()),
                    status: ToolStatus::Succeeded,
                    changes: Vec::new(),
                    images: Vec::new(),
                },
            ),
        ] {
            store.append_item(&meta.id, &item).unwrap();
        }
        let mut search = MessageSearch::new(store.clone());
        let ids = [meta.id.clone()];

        let found = search.find(&ids, &query("lantern"));
        assert_eq!(found[&meta.id].item_id, "2", "the latest message wins");
        assert!(search.find(&ids, &query("secret-path")).is_empty());
        assert!(
            search.find(&ids, &query("where shelf")).is_empty(),
            "the words must share a message"
        );

        assert!(search.find(&ids, &query("cellar")).is_empty());
        store
            .append_item(&meta.id, &replied("4", "Now it is in the cellar"))
            .unwrap();
        assert_eq!(
            search.find(&ids, &query("cellar"))[&meta.id].item_id,
            "4",
            "a message written since the last search is found"
        );
    }

    #[test]
    fn a_chat_that_cannot_be_read_does_not_stop_the_search() {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let (damaged, good) = (chat("Damaged", None), chat("Good", None));
        for meta in [&damaged, &good] {
            store.save_meta(meta).unwrap();
            store.append_item(&meta.id, &said("1", "lantern")).unwrap();
        }
        let log = dir
            .path()
            .join("threads")
            .join(damaged.id.as_str())
            .join("log.jsonl");
        std::fs::write(log, "not json\nnot json\n").unwrap();

        let found =
            MessageSearch::new(store).find(&[damaged.id, good.id.clone()], &query("lantern"));
        assert_eq!(found.keys().collect::<Vec<_>>(), [&good.id]);
    }

    #[test]
    fn titles_come_before_messages_and_chats_put_away_come_last() {
        let mut threads = [
            chat("Holiday", None),
            chat("Groceries", None),
            chat("Parser notes", None),
            chat("Old parser", Some(1)),
            chat("Parser someday", None),
        ];
        threads[4].set_snoozed(Some(Snooze::UntilWoken));
        let excerpts = HashMap::from([(
            threads[0].id.clone(),
            Excerpt::new("m", "the parser again", &query("parser")),
        )]);
        let matches = Matches::of(&threads, &query("parser"), &excerpts, 1);
        let titles: Vec<&str> = (0..matches.len())
            .filter_map(|index| matches.get(index))
            .map(|found| found.meta.title.as_str())
            .collect();
        assert_eq!(
            titles,
            ["Parser notes", "Holiday", "Parser someday", "Old parser"]
        );
        assert_eq!(matches.open.len(), 2);
        assert!(matches.open[0].excerpt.is_none());
        assert!(matches.open[1].excerpt.is_some());
    }
}
