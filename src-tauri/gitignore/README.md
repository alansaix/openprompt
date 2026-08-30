# .gitignore templates

The same collection GitHub Desktop offers when you create a repository. It reads
`static/gitignore/*.gitignore`, a submodule of [github/gitignore][upstream], and
takes each template's name from the file name — so these files are that
directory, copied verbatim.

- Source: [github/gitignore][upstream]
- Revision: `32652622a46d7588a40b155ad309da6a7d6f9690` (2026-08-25)
- Licence: CC0 1.0 Universal (see `LICENSE`) — public domain dedication.

Only the root templates are here, which is the set GitHub Desktop lists: its
lookup reads the directory without recursing, so upstream's `Global/` and
`community/` folders are not offered.

## Updating

Re-copy the root templates, then regenerate the lookup table so the two agree:

```bash
git clone --depth 1 https://github.com/github/gitignore /tmp/gitignore
cp /tmp/gitignore/*.gitignore src-tauri/gitignore/
cargo test -p openprompt --lib gitignore
```

`src/gitignore.rs` embeds each file with `include_str!`, so a template that is
added or removed needs a matching line there; `every_template_file_is_listed`
fails until it is.

[upstream]: https://github.com/github/gitignore
