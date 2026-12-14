//! People's names: given, family and preferred. Shown as preferred-or-given
//! then family (the database computes the same as `users.name`), greeted by
//! preferred-or-given, sorted by family then given.

fn part(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// `Alex Kim`: preferred-or-given, then family; empty when there's no name.
pub fn display(given: Option<&str>, family: Option<&str>, preferred: Option<&str>) -> String {
    let first = part(preferred).or(part(given));
    match (first, part(family)) {
        (Some(f), Some(l)) => format!("{f} {l}"),
        (Some(f), None) => f.to_owned(),
        (None, Some(l)) => l.to_owned(),
        (None, None) => String::new(),
    }
}

/// Who an email greets: preferred-or-given, else family.
pub fn greeting(
    given: Option<&str>,
    family: Option<&str>,
    preferred: Option<&str>,
) -> Option<String> {
    part(preferred)
        .or(part(given))
        .or(part(family))
        .map(str::to_owned)
}

/// Family, then given, then email, ignoring case: nameless people sort by email after the named.
pub fn sort_key(
    given: Option<&str>,
    family: Option<&str>,
    email: &str,
) -> (bool, String, String, String) {
    let lower = |s: Option<&str>| part(s).unwrap_or_default().to_lowercase();
    (
        part(family).is_none() && part(given).is_none(),
        // One-word names (no family name) sort by that word.
        lower(part(family).or(part(given))),
        lower(given),
        email.to_lowercase(),
    )
}

/// A name as one string, split: `Last, First` on the comma (Canvas), else on
/// the last space; one word is a given name. Returns `(given, family)`.
pub fn split(full: &str) -> (Option<String>, Option<String>) {
    let full = full.trim();
    let own = |s: &str| Some(s.trim()).filter(|s| !s.is_empty()).map(str::to_owned);
    if let Some((family, given)) = full.split_once(',') {
        return (own(given), own(family));
    }
    match full.rsplit_once(char::is_whitespace) {
        Some((given, family)) => (own(given), own(family)),
        None => (own(full), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_show_preferred_or_given_then_family() {
        assert_eq!(
            display(Some("Alexandra"), Some("Kim"), None),
            "Alexandra Kim"
        );
        assert_eq!(
            display(Some("Alexandra"), Some("Kim"), Some("Alex")),
            "Alex Kim"
        );
        assert_eq!(display(Some(" "), Some("Kim"), Some("")), "Kim");
        assert_eq!(display(Some("Cher"), None, None), "Cher");
        assert_eq!(display(None, None, None), "");
        assert_eq!(
            greeting(Some("Alexandra"), Some("Kim"), Some("Alex")).as_deref(),
            Some("Alex")
        );
        assert_eq!(greeting(None, Some("Kim"), None).as_deref(), Some("Kim"));
    }

    #[test]
    fn names_split_on_the_comma_or_the_last_space() {
        let s = |g: &str, f: &str| {
            (
                Some(g.to_owned()).filter(|x| !x.is_empty()),
                Some(f.to_owned()).filter(|x| !x.is_empty()),
            )
        };
        assert_eq!(split("Mary Ann de la Cruz"), s("Mary Ann de la", "Cruz"));
        assert_eq!(split("Nguyen, Linh"), s("Linh", "Nguyen"));
        assert_eq!(split("de la Cruz, Mary Ann"), s("Mary Ann", "de la Cruz"));
        assert_eq!(split("Cher"), s("Cher", ""));
        assert_eq!(split("  "), s("", ""));
    }

    #[test]
    fn people_sort_by_family_then_given_with_the_nameless_last() {
        let mut people = [
            sort_key(Some("Zoe"), Some("Adams"), "z@x"),
            sort_key(None, None, "a@x"),
            sort_key(Some("Amy"), Some("adams"), "y@x"),
            sort_key(Some("Bo"), Some("Brown"), "b@x"),
            sort_key(Some("Cher"), None, "c@x"),
        ];
        people.sort();
        let emails: Vec<&str> = people.iter().map(|p| p.3.as_str()).collect();
        assert_eq!(emails, ["y@x", "z@x", "b@x", "c@x", "a@x"]);
    }
}
