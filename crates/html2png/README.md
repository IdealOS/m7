# html2png

Draws an HTML file, a web page or an email to a PNG with
[simplehtml](https://crates.io/crates/simplehtml) and
[simplehtml-paint](https://crates.io/crates/simplehtml-paint). Everything runs
on the CPU, with no browser and no GPU. Use it for email previews, thumbnails
and snapshot tests.

```sh
html2png newsletter.eml                 # writes newsletter.png, 600 px wide
html2png page.html --width 1024 --scale 2 --height 768 -o thumb.png
html2png https://example.com/ --pictures on
html2png help.html --profile first-party --dark
```

## Input

- An `.html` file.
- An `.eml` file. html2png uses the email's HTML part, or its plain text if it
  has no HTML part. Pictures attached by Content-ID are drawn where the HTML
  names them (`cid:`).
- An `http:` or `https:` URL.
- `-` to read HTML from stdin.

## Options

- **`--width PX`**: the view's width in CSS pixels. The default is 600, the
  width email is designed for. A page that can't be that narrow is drawn
  smaller to fit, as mail apps do.
- **`--scale N`**: device pixels per CSS pixel. Use 2 for Retina.
- **`--height PX`**: draw only the top of the page. By default
  (`--full-page`) the whole page is drawn, up to 16384 px.
- **`--dark`**: turn a light page dark, as for a dark theme.
- **`--pictures embedded|on|off`**: which pictures to load.
  - `embedded`, the default, loads `data:` URLs, an email's attachments, and a
    first-party page's local files.
  - `on` loads pictures from the web as well. A remote picture in an email
    tells its sender the email was opened, so the default leaves them out.
  - `off` loads none.
- **`--profile untrusted|first-party`**: `untrusted`, the default, is for
  email and the web. `first-party` is for your own pages: their local
  pictures load and their own link schemes are kept.
- **`--dump`**: print the page's box tree: its nodes and their computed
  styles.
- **`--dump-paints`**: print the layout's paint list.

## Licence

MIT or Apache-2.0, at your option.
