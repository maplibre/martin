use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use tracing::warn;

/// Resolver for transforming names into unique, non-reserved names
#[derive(Debug, Default, Clone)]
pub struct IdResolver {
    /// name -> unique name
    names: Arc<Mutex<HashMap<String, String>>>,
    /// reserved names
    reserved: HashSet<&'static str>,
}

impl IdResolver {
    /// Creates a new `IdResolver` with the given reserved keywords.
    ///
    /// Assumes that reserved keywords never end in a "dot number" (e.g., "catalog.1")
    #[must_use]
    pub fn new(reserved_keywords: &[&'static str]) -> Self {
        Self {
            names: Arc::new(Mutex::new(HashMap::new())),
            reserved: reserved_keywords.iter().copied().collect(),
        }
    }

    /// Makes sure that every source has a unique, non-reserved name
    ///
    /// Replace non-alphanumeric characters or dashes/dots/underscores with dashes.
    /// If an unique source name already exists in the self.names structure ".1", ".2", etc. is appended.
    /// For every name which is changed, a warning is logged.
    ///
    /// ```
    /// let reserved = &["catalog"];
    /// let r = martin::config::primitives::IdResolver::new(reserved);
    ///
    /// // catalog is a reserved name => needs renaming
    /// assert_eq!(r.resolve("catalog", "catalog1".to_string()), "catalog.1");
    /// // same unique_name => same index
    /// assert_eq!(r.resolve("catalog", "catalog1".to_string()), "catalog.1");
    /// // different unique_name => different index
    /// assert_eq!(r.resolve("catalog", "catalog2".to_string()), "catalog.2");
    ///
    /// // disallowed characters are replaced with underscores
    /// assert_eq!(r.resolve("name with disallowed chäractérs 😃", "".to_string()), "name-with-disallowed-ch-ract-rs--");
    /// assert_eq!(r.resolve("name-with_allowed.chars", "".to_string()), "name-with_allowed.chars");
    ///
    /// // not a reserved name => no renaming
    /// assert_eq!(r.resolve("different_name", "different_name1".to_string()), "different_name");
    /// // same unique_name => same index
    /// assert_eq!(r.resolve("different_name", "different_name1".to_string()), "different_name");
    /// // different unique_name => different index
    /// assert_eq!(r.resolve("different_name", "different_name2".to_string()), "different_name.1");
    /// ```
    #[must_use]
    pub fn resolve(&self, name: &str, unique_name: String) -> String {
        let info = if name == unique_name {
            None
        } else {
            Some(unique_name.clone())
        };
        let stanitised_name = Self::sanitise(name);

        let is_reserved_name = self.reserved.contains(stanitised_name.as_str());
        let mut names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        // simple case if names need not be renamed
        if !is_reserved_name {
            match names.entry(stanitised_name.clone()) {
                Entry::Vacant(e) => {
                    if stanitised_name != name {
                        warn!(
                            source.id.old = %name,
                            source.id.new = %stanitised_name,
                            source.info = %info.as_deref().unwrap_or(""),
                            "Source was renamed: ID may only contain alpha-numeric characters or `._-`"
                        );
                    }
                    e.insert(unique_name);
                    return stanitised_name;
                }
                Entry::Occupied(e) => {
                    if e.get() == &unique_name {
                        return stanitised_name;
                    }
                }
            }
        }

        // need to rename => try ".1", ".2", etc. until the value matches
        // assumes that reserved keywords never end in a "dot number" => no special case for this
        let mut index: i32 = 1;
        loop {
            let new_name = format!("{stanitised_name}.{index}");
            index = index
                .checked_add(1)
                .expect("source name collision count should not exceed i32::MAX");
            match names.entry(new_name.clone()) {
                // found new name
                Entry::Vacant(e) => {
                    if is_reserved_name {
                        warn!(
                            source.id.old = %name,
                            source.id.new = %new_name,
                            source.info = %info.as_deref().unwrap_or(""),
                            "Reserved keyword may not be used as a source; renamed"
                        );
                    } else {
                        warn!(
                            source.id.old = %name,
                            source.id.new = %new_name,
                            source.info = %info.as_deref().unwrap_or(""),
                            "Source was renamed: ID must be unique and contain only alpha-numeric characters or `._-`"
                        );
                    }
                    e.insert(unique_name);
                    return new_name;
                }
                Entry::Occupied(e) => {
                    if e.get() == &unique_name {
                        // found existing name
                        return new_name;
                    }
                }
            }
        }
    }
    /// replace prohibited characters, except underscores, dashes, and dots with dashes.
    fn sanitise(name: &str) -> String {
        name.replace(
            |c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.' && c != '-',
            "-",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_resolve() {
        let reserved = ["reserved"];
        let r = IdResolver::new(&reserved);

        assert_eq!(r.resolve("a", "a".to_owned()), "a");
        assert_eq!(r.resolve("a", "a".to_owned()), "a");
        assert_eq!(r.resolve("a", "b".to_owned()), "a.1");
        assert_eq!(r.resolve("a", "b".to_owned()), "a.1");
        assert_eq!(r.resolve("b", "a".to_owned()), "b");
        assert_eq!(r.resolve("b", "a".to_owned()), "b");
        // reserved
        assert_eq!(r.resolve("reserved", "a".to_owned()), "reserved.1");
        assert_eq!(r.resolve("reserved", "a".to_owned()), "reserved.1");
        assert_eq!(r.resolve("reserved", "b".to_owned()), "reserved.2");
        // special characters
        assert_eq!(r.resolve("a.1", "a".to_owned()), "a.1.1");
        assert_eq!(r.resolve("a.1", "b".to_owned()), "a.1");
        assert_eq!(r.resolve("a b", "a b".to_owned()), "a-b");
        assert_eq!(r.resolve("a b", "ab2".to_owned()), "a-b.1");
    }

    #[test]
    fn font_json_is_reserved_for_the_font_list_route() {
        // A source named font.json would lose its TileJSON URL to GET /font.json.
        let r = IdResolver::new(crate::srv::RESERVED_KEYWORDS);

        assert_eq!(r.resolve("font.json", "font.json".to_owned()), "font.json.1");
        assert_eq!(r.resolve("font.json", "font.json".to_owned()), "font.json.1");
        assert_eq!(r.resolve("font", "font".to_owned()), "font.1");
    }
}
