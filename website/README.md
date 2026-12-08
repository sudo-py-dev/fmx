# FMX website

The FMX landing page. A small Rust program builds it into static files; the result is committed in `dist`, so Vercel needs no Rust toolchain.

## Build

```sh
cargo run --release
```

Edit `static/index.html`, `static/style.css`, `static/app.js` or `static/translations.js`, rebuild, and commit both the source and `dist`. The build writes the English page to `dist/index.html`, one translated page per language to `dist/<code>/index.html`, and `dist/sitemap.xml`.

Run the tests with `node --test tests/i18n.test.js`.

## Preview

```sh
npx --yes serve dist -l 8080
```

## Deploy

Import the repository into Vercel, set **Root Directory** to `website` and the framework to **Other**. `vercel.json` serves `dist`. No environment variables are needed.

## Download links

The page reads the latest release of `sudo-py-dev/fmx` from the public GitHub API and links the matching Windows, macOS, Debian, Linux and Android files. If the API fails or a file is missing, the buttons link to the release page. Nothing loads from Google or other font CDNs.
