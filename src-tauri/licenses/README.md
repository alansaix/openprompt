# Licence templates

The same collection GitHub Desktop offers when you create a repository. Its
build step reads `choosealicense.com/_licenses/*.txt` into
`static/available-licenses.json`, taking each entry's name from the front
matter as `nickname || title` — so these files are that directory, verbatim.

- Source: [github/choosealicense.com][upstream]
- Revision: `d6277c04899ce98b13d713186b48d110ac998d0b` (2026-07-12)
- Licence: MIT, see `LICENSE.md` (the site's own terms; each `.txt` is the
  text of the licence it names).

Front matter is parsed at runtime in `src/licenses.rs` rather than stripped
here, so these stay byte-identical to upstream and `hidden`/`featured` keep
meaning what they mean upstream.

## Updating

```bash
git clone --depth 1 https://github.com/github/choosealicense.com /tmp/cal
cp /tmp/cal/_licenses/*.txt src-tauri/licenses/
cargo test -p openprompt --lib licenses
```

`src/licenses.rs` embeds each file with `include_str!`, so one added or removed
needs a matching line there; `every_license_file_is_listed` fails until it is.

[upstream]: https://github.com/github/choosealicense.com
