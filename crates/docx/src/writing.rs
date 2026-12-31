//! A document as Writer keeps it (`apps/writer/src/model.ts`, `tables.ts` and `paper.ts`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// A document, with its pictures beside it: a [`Picture`] says which it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Writing {
    /// What the file says its title is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub page: Page,
    pub paras: Vec<Para>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, Table>,
    #[serde(skip)]
    pub images: Vec<Image>,
    /// What isn't in it, by kind (`footnote`), and how many of each there were.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub left_out: BTreeMap<String, u32>,
    /// Fonts there aren't here, and the ones their text is in instead.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fonts: BTreeMap<String, String>,
}

/// A PNG or JPEG.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

impl Image {
    /// `bytes`, if they're one.
    pub fn of(bytes: Vec<u8>) -> Option<Image> {
        let mime = match &bytes[..] {
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            _ => return None,
        };
        Some(Image { mime, bytes })
    }
}

/// How text looks where that's unlike its paragraph's style. Sizes are in points.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underline: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub text: String,
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub table: String,
    pub row: String,
    pub column: String,
}

/// A picture, `w` by `h` px: number `image` of the document's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub image: usize,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Para {
    pub style: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<Run>,
    /// How its end looks, if not as its last words do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<Look>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    /// Its list's numbers go on from those of the one before.
    #[serde(rename = "goesOn", skip_serializing_if = "std::ops::Not::not")]
    pub goes_on: bool,
    /// Its number in the file, if its list has them.
    #[serde(skip)]
    pub(crate) number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<f32>,
    /// It starts a page.
    #[serde(rename = "break", skip_serializing_if = "std::ops::Not::not")]
    pub breaks: bool,
    /// The paper from it on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<Page>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<Cell>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
}

impl Para {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub id: String,
    pub w: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Table {
    pub columns: Vec<Column>,
    /// Its first row is a heading.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub head: bool,
    /// It has no lines.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bare: bool,
}

/// The paper, in px. Its size is as it is upright.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub paper: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    pub margins: String,
    /// Top, right, bottom, left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sides: Option<[f32; 4]>,
    pub landscape: bool,
    pub numbers: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub facing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

impl Page {
    /// The page a document's data says, as Writer reads it (`readPage` in `paper.ts`).
    fn of(v: &Value) -> Page {
        let text = |k: &str, usual: &str| v[k].as_str().unwrap_or(usual).to_owned();
        Page {
            paper: text("paper", "letter"),
            size: serde_json::from_value(v["size"].clone()).ok(),
            margins: text("margins", "normal"),
            sides: serde_json::from_value(v["sides"].clone()).ok(),
            landscape: v["landscape"] == true,
            numbers: v["numbers"] != false,
            facing: v["facing"] == true,
        }
    }
}

impl Default for Page {
    fn default() -> Page {
        Page {
            paper: "letter".into(),
            size: None,
            margins: "normal".into(),
            sides: None,
            landscape: false,
            numbers: false,
            facing: false,
        }
    }
}

impl Writing {
    /// Have `there` as the pictures, in the place of the blobs [`Self::of`] gave: those that
    /// are none are left out. How many paragraphs that leaves out.
    pub fn keep_images(&mut self, there: Vec<Option<Image>>) -> u32 {
        let mut at = Vec::new();
        for image in there {
            at.push(image.map(|i| {
                self.images.push(i);
                self.images.len() - 1
            }));
        }
        let mut gone = 0;
        for p in &mut self.paras {
            let Some(picture) = &mut p.picture else { continue };
            match at.get(picture.image).copied().flatten() {
                Some(n) => picture.image = n,
                // Its paragraph stays: a section or a page may start at it.
                None => {
                    p.picture = None;
                    gone += 1;
                }
            }
        }
        gone
    }

    /// The document a `Writing`'s data says, and the blob each picture is, as [`Self::data`]
    /// has them. What isn't as it should be is left out, as Writer leaves it. What's placed
    /// on its pages is counted in `left_out`.
    pub fn of(data: &Value) -> (Writing, Vec<String>) {
        let none = Map::new();
        let blocks = data["blocks"].as_object().unwrap_or(&none);
        let mut ids: Vec<&str> =
            data["order"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let listed: std::collections::HashSet<&str> = ids.iter().copied().collect();
        // One that isn't listed comes last.
        ids.extend(blocks.keys().map(String::as_str).filter(|k| !listed.contains(k)));
        let mut blobs: Vec<String> = Vec::new();
        let mut paras = Vec::new();
        for id in ids {
            let Some(mut block) = blocks.get(id).cloned() else { continue };
            if let Some(o) = block.as_object_mut()
                && let Some(p) = o.get_mut("picture")
            {
                let Some(blob) = p["blob"]["$blob"].as_str().map(str::to_owned) else { continue };
                let n = blobs.iter().position(|b| *b == blob).unwrap_or_else(|| {
                    blobs.push(blob);
                    blobs.len() - 1
                });
                *p = json!({"image": n, "w": p["w"], "h": p["h"]});
                o.remove("runs");
            }
            if let Some(o) = block.as_object_mut()
                && let Some(s) = o.remove("section")
            {
                o.insert("section".into(), json!(Page::of(&s)));
            }
            if let Ok(p) = serde_json::from_value::<Para>(block) {
                paras.push(p);
            }
        }
        let tables = data["tables"].as_object().unwrap_or(&none);
        let table = |(id, t): (&String, &Value)| Some((id.clone(), serde_json::from_value(t.clone()).ok()?));
        let placed = data["placed"].as_object().map_or(0, |p| p.values().filter(|v| !v.is_null()).count());
        let writing = Writing {
            title: data["title"].as_str().map(str::to_owned).filter(|t| !t.is_empty()),
            page: Page::of(&data["page"]),
            paras,
            tables: tables.iter().filter_map(table).collect(),
            left_out: (placed > 0).then(|| ("placed".to_owned(), placed as u32)).into_iter().collect(),
            ..Writing::default()
        };
        (writing, blobs)
    }

    /// It as a `Writing` document's data, picture `n` being the blob `blobs[n]`. One whose
    /// blob is missing is left out. What else was is in its `imported`, for Writer to say.
    pub fn data(&self, blobs: &[String]) -> Value {
        let mut blocks = Map::new();
        let mut order = Vec::new();
        for (i, p) in self.paras.iter().enumerate() {
            let mut v = serde_json::to_value(p).expect("plain data");
            let o = v.as_object_mut().expect("an object");
            if let Some(pic) = &p.picture {
                let Some(blob) = blobs.get(pic.image) else { continue };
                o.remove("runs");
                o.insert("picture".into(), json!({"blob": {"$blob": blob}, "w": pic.w, "h": pic.h}));
            } else {
                o.entry("runs").or_insert_with(|| json!([]));
            }
            let id = format!("w{i:x}");
            blocks.insert(id.clone(), v);
            order.push(id);
        }
        let mut data = json!({
            "page": self.page, "blocks": blocks, "order": order, "opening": self.opening(),
        });
        if let Some(t) = &self.title {
            data["title"] = json!(t);
        }
        if !self.left_out.is_empty() || !self.fonts.is_empty() {
            data["imported"] = json!({"leftOut": self.left_out, "fonts": self.fonts});
        }
        if !self.tables.is_empty() {
            data["tables"] = json!(self.tables);
        }
        data
    }

    /// The first words of it, to know it by in a list.
    pub fn opening(&self) -> String {
        let first = self.paras.iter().map(Para::text).find(|t| !t.trim().is_empty());
        first.map(|t| t.trim().chars().take(80).collect()).unwrap_or_default()
    }
}
