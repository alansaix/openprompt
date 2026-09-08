//! The licences the New Repository form offers.
//!
//! The same collection GitHub Desktop lists, taken verbatim from
//! `github/choosealicense.com`. Its build step reads `_licenses/*.txt` into
//! `available-licenses.json` and names each entry `nickname || title`; this
//! module does the same, but parses the front matter here so the vendored
//! files stay byte-identical to upstream.
//!
//! See `licenses/README.md` for the revision and how to refresh the set.

/// (file stem, raw file content including front matter) for every licence.
const FILES: &[(&str, &str)] = &[
    ("0bsd", include_str!("../licenses/0bsd.txt")),
    ("afl-3.0", include_str!("../licenses/afl-3.0.txt")),
    ("agpl-3.0", include_str!("../licenses/agpl-3.0.txt")),
    ("apache-2.0", include_str!("../licenses/apache-2.0.txt")),
    ("artistic-2.0", include_str!("../licenses/artistic-2.0.txt")),
    (
        "blueoak-1.0.0",
        include_str!("../licenses/blueoak-1.0.0.txt"),
    ),
    (
        "bsd-2-clause-patent",
        include_str!("../licenses/bsd-2-clause-patent.txt"),
    ),
    ("bsd-2-clause", include_str!("../licenses/bsd-2-clause.txt")),
    (
        "bsd-3-clause-clear",
        include_str!("../licenses/bsd-3-clause-clear.txt"),
    ),
    ("bsd-3-clause", include_str!("../licenses/bsd-3-clause.txt")),
    ("bsd-4-clause", include_str!("../licenses/bsd-4-clause.txt")),
    ("bsl-1.0", include_str!("../licenses/bsl-1.0.txt")),
    ("cc-by-4.0", include_str!("../licenses/cc-by-4.0.txt")),
    ("cc-by-sa-4.0", include_str!("../licenses/cc-by-sa-4.0.txt")),
    ("cc0-1.0", include_str!("../licenses/cc0-1.0.txt")),
    ("cecill-2.1", include_str!("../licenses/cecill-2.1.txt")),
    (
        "cern-ohl-p-2.0",
        include_str!("../licenses/cern-ohl-p-2.0.txt"),
    ),
    (
        "cern-ohl-s-2.0",
        include_str!("../licenses/cern-ohl-s-2.0.txt"),
    ),
    (
        "cern-ohl-w-2.0",
        include_str!("../licenses/cern-ohl-w-2.0.txt"),
    ),
    ("ecl-2.0", include_str!("../licenses/ecl-2.0.txt")),
    ("epl-1.0", include_str!("../licenses/epl-1.0.txt")),
    ("epl-2.0", include_str!("../licenses/epl-2.0.txt")),
    ("eupl-1.1", include_str!("../licenses/eupl-1.1.txt")),
    ("eupl-1.2", include_str!("../licenses/eupl-1.2.txt")),
    ("gfdl-1.3", include_str!("../licenses/gfdl-1.3.txt")),
    ("gpl-2.0", include_str!("../licenses/gpl-2.0.txt")),
    ("gpl-3.0", include_str!("../licenses/gpl-3.0.txt")),
    ("isc", include_str!("../licenses/isc.txt")),
    ("lgpl-2.1", include_str!("../licenses/lgpl-2.1.txt")),
    ("lgpl-3.0", include_str!("../licenses/lgpl-3.0.txt")),
    ("lppl-1.3c", include_str!("../licenses/lppl-1.3c.txt")),
    ("mit-0", include_str!("../licenses/mit-0.txt")),
    ("mit", include_str!("../licenses/mit.txt")),
    ("mpl-2.0", include_str!("../licenses/mpl-2.0.txt")),
    ("ms-pl", include_str!("../licenses/ms-pl.txt")),
    ("ms-rl", include_str!("../licenses/ms-rl.txt")),
    ("mulanpsl-2.0", include_str!("../licenses/mulanpsl-2.0.txt")),
    ("ncsa", include_str!("../licenses/ncsa.txt")),
    ("odbl-1.0", include_str!("../licenses/odbl-1.0.txt")),
    ("ofl-1.1", include_str!("../licenses/ofl-1.1.txt")),
    ("osl-3.0", include_str!("../licenses/osl-3.0.txt")),
    ("postgresql", include_str!("../licenses/postgresql.txt")),
    ("unlicense", include_str!("../licenses/unlicense.txt")),
    ("upl-1.0", include_str!("../licenses/upl-1.0.txt")),
    ("vim", include_str!("../licenses/vim.txt")),
    ("wtfpl", include_str!("../licenses/wtfpl.txt")),
    ("zlib", include_str!("../licenses/zlib.txt")),
];

/// One licence, as the form needs it.
#[derive(Clone, Copy)]
pub struct License {
    /// What the dropdown shows: the front matter's `nickname`, else its `title`.
    pub name: &'static str,
    /// Upstream's "recommend this one" flag - these sort to the top.
    pub featured: bool,
    /// The licence text, front matter removed.
    pub body: &'static str,
}

/// The five tokens a licence text can carry, as GitHub Desktop fills them.
pub struct Fields<'a> {
    pub fullname: &'a str,
    pub email: &'a str,
    pub project: &'a str,
    pub description: &'a str,
    pub year: &'a str,
}

/// One top-level `key: value` out of a YAML front-matter block.
///
/// Only the four scalars the form needs, and only at column zero: the block
/// also holds nested maps (`using:`) and lists (`permissions:`), which this
/// deliberately walks straight past rather than pulling in a YAML parser.
fn field<'a>(front: &'a str, key: &str) -> Option<&'a str> {
    front.lines().find_map(|l| {
        let rest = l.strip_prefix(key)?.strip_prefix(':')?;
        // `titles:` must not answer for `title`.
        (!l.starts_with(char::is_whitespace)).then(|| rest.trim())
    })
}

/// Split `---` front matter from the licence text below it.
fn parse(raw: &'static str) -> Option<License> {
    let after_open = raw
        .strip_prefix("---\n")
        .or_else(|| raw.strip_prefix("---\r\n"))?;
    let close = after_open.find("\n---")?;
    let front = &after_open[..close];
    let body = after_open[close + 4..].trim_start_matches(['\r', '\n']);

    // Upstream can mark a licence hidden; GitHub Desktop drops those.
    if field(front, "hidden") == Some("true") {
        return None;
    }
    let name = field(front, "nickname").or_else(|| field(front, "title"))?;
    Some(License {
        name,
        featured: field(front, "featured") == Some("true"),
        body,
    })
}

/// Every licence the form offers: featured first, then by name, as GitHub
/// Desktop orders them.
pub fn all() -> Vec<License> {
    let mut out: Vec<License> = FILES.iter().filter_map(|(_, raw)| parse(raw)).collect();
    out.sort_by(|a, b| b.featured.cmp(&a.featured).then_with(|| a.name.cmp(b.name)));
    out
}

/// Licence names for the form's dropdown.
pub fn names() -> Vec<&'static str> {
    all().into_iter().map(|l| l.name).collect()
}

/// A licence's text, if the name is one we ship.
pub fn body(name: &str) -> Option<&'static str> {
    all().into_iter().find(|l| l.name == name).map(|l| l.body)
}

/// Fill a licence's placeholders.
///
/// Upstream is inconsistent about whether a token is written `[year]` or
/// `{year}`, so both forms are replaced - the same normalisation GitHub Desktop
/// does. Tokens outside this set (`[yyyy]`, `[projecturl]`) are left alone,
/// also as GitHub Desktop leaves them.
pub fn fill(body: &str, f: &Fields) -> String {
    let mut out = body.to_string();
    for (token, value) in [
        ("fullname", f.fullname),
        ("email", f.email),
        ("project", f.project),
        ("description", f.description),
        ("year", f.year),
    ] {
        out = out
            .replace(&format!("[{token}]"), value)
            .replace(&format!("{{{token}}}"), value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `include_str!` is resolved from a hand-listed table, so a licence added
    /// to the directory is invisible until it is listed here.
    #[test]
    fn every_license_file_is_listed() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("licenses");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .expect("licenses/ ships with the crate")
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".txt").map(str::to_string)
            })
            .collect();
        on_disk.sort();
        let mut listed: Vec<String> = FILES.iter().map(|(stem, _)| stem.to_string()).collect();
        listed.sort();
        assert_eq!(
            listed, on_disk,
            "src/licenses.rs and licenses/ disagree - see licenses/README.md"
        );
    }

    /// Names are GitHub Desktop's: `nickname` when upstream gives one, else
    /// `title` - and featured licences come first.
    #[test]
    fn names_and_order_match_github_desktop() {
        let all = all();
        assert!(all.len() > 40, "the whole collection: {}", all.len());

        // `title: MIT License` with no nickname; `nickname: GNU GPLv3` wins
        // over its much longer title.
        let names = names();
        assert!(names.contains(&"MIT License"), "{names:?}");
        assert!(names.contains(&"GNU GPLv3"), "{names:?}");
        assert!(
            !names.contains(&"GNU General Public License v3.0"),
            "the nickname replaces the title, it does not join it"
        );

        // Upstream features exactly these three, and they lead the list.
        let featured: Vec<&str> = all.iter().filter(|l| l.featured).map(|l| l.name).collect();
        assert_eq!(
            featured,
            ["Apache License 2.0", "GNU GPLv3", "MIT License"],
            "the featured set changed upstream"
        );
        let leading: Vec<&str> = all.iter().take(3).map(|l| l.name).collect();
        assert_eq!(leading, featured, "featured licences do not lead the list");
        // The rest are alphabetical.
        let rest: Vec<&str> = all.iter().skip(3).map(|l| l.name).collect();
        let mut sorted = rest.clone();
        sorted.sort();
        assert_eq!(rest, sorted, "non-featured licences are not in name order");
    }

    /// Front matter is stripped and the licence text kept, byte for byte.
    #[test]
    fn body_is_the_license_text_without_front_matter() {
        let mit = body("MIT License").expect("MIT is offered");
        assert!(
            mit.starts_with("MIT License\n"),
            "{}",
            &mit[..40.min(mit.len())]
        );
        assert!(
            !mit.contains("spdx-id:"),
            "front matter leaked into the body"
        );
        assert!(
            !mit.starts_with('\n'),
            "body starts at the text, not a blank line"
        );
        assert!(mit.contains("Copyright (c) [year] [fullname]"));
        for l in all() {
            assert!(!l.body.trim().is_empty(), "{} has no text", l.name);
            assert!(!l.body.contains("\n---\n"), "{} kept a delimiter", l.name);
        }
        assert_eq!(body("Not A Licence"), None);
    }

    /// The five tokens GitHub Desktop fills, in both bracket and brace form -
    /// and nothing else touched.
    #[test]
    fn placeholders_are_filled_like_github_desktop() {
        let f = Fields {
            fullname: "Ada Lovelace",
            email: "ada@example.com",
            project: "demo-app",
            description: "A demo",
            year: "2026",
        };
        let out = fill(
            "[year] [fullname] <[email]> {project}: {description} [yyyy] [projecturl]",
            &f,
        );
        assert_eq!(
            out, "2026 Ada Lovelace <ada@example.com> demo-app: A demo [yyyy] [projecturl]",
            "the five tokens fill; anything else is left as upstream wrote it"
        );

        // The real thing: a filled MIT carries no leftover placeholder.
        let mit = fill(body("MIT License").unwrap(), &f);
        assert!(mit.contains("Copyright (c) 2026 Ada Lovelace"), "{mit}");
        assert!(
            !mit.contains("[year]") && !mit.contains("[fullname]"),
            "{mit}"
        );
    }
}
