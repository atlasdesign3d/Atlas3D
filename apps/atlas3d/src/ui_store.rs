//! Model stores inside ATLAS, brought over from the Unity version:
//!
//! * **Sketchfab** (official Data API v3, the same calls as Sketchfab's own
//!   Blender add-on): trending this week, popular / most viewed / recent,
//!   categories, «with bones» / «animated» filters, a model card (picture,
//!   description, licence, formats with their size) and download + import
//!   without leaving the app. Searching needs no account; downloading needs
//!   the person's own API token (sketchfab.com → Settings → Password & API),
//!   kept only in this device's preferences.
//! * **SFMLab** (public list API, no key): search with pictures, authors and
//!   views; adult content is always filtered out. Downloading needs an SFMLab
//!   account on its own website, so «Download on SFMLab» opens the project's
//!   page in the browser.
//!
//! Every network request and picture decode runs on a worker thread; the UI
//! only reads finished results from a channel, so the app never freezes.

use crate::app::App;
use crate::tr;
use crate::ui::tokens;
use eframe::egui::{self, RichText, Vec2};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

const SF_API: &str = "https://api.sketchfab.com/v3";
const SM_API: &str = "https://sfmlab.com/api/projects/list/";

/// (Sketchfab category slug, name). Empty slug = all.
const SF_CATS: [(&str, &str); 12] = [
    ("", "All"),
    ("characters-creatures", "Characters"),
    ("people", "People"),
    ("cars-vehicles", "Vehicles"),
    ("weapons-military", "Weapons"),
    ("architecture", "Architecture"),
    ("nature-plants", "Nature"),
    ("furniture-home", "Furniture"),
    ("animals-pets", "Animals"),
    ("science-technology", "Technology"),
    ("food-drink", "Food"),
    ("places-travel", "Places"),
];
const SF_SORTS: [(&str, &str); 3] = [("-likeCount", "Popular"), ("-viewCount", "Most viewed"), ("-publishedAt", "Recent")];
const SM_SORTS: [(&str, &str); 3] = [("-popularity", "Popular"), ("-views", "Most viewed"), ("-published_date", "Recent")];
const SF_FILTERS: [&str; 3] = ["With or without bones", "With bones", "Animated"];

/// Texts kept in constants (checked by `every_ui_text_is_translated`).
#[cfg(test)]
pub fn texts() -> Vec<&'static str> {
    let mut v: Vec<&str> = SF_CATS.iter().map(|c| c.1).collect();
    v.extend(SF_SORTS.iter().chain(SM_SORTS.iter()).map(|s| s.1));
    v.extend(SF_FILTERS);
    v.extend(["glTF (zip) · recommended", "GLB (a single file)", "Original file (zip)", "faces"]);
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Site {
    Sketchfab,
    Sfmlab,
}

/// One model of a result list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub author: String,
    /// Small picture for the card and a bigger one for the model's card.
    pub thumb: String,
    pub big: String,
    pub faces: String,
    pub likes: String,
    pub views: String,
    pub rigged: bool,
    pub animated: bool,
    /// Sketchfab formats offered: (kind, size in bytes).
    pub archives: Vec<(String, u64)>,
    pub usdz: bool,
}

enum Msg {
    Page { gen: u64, trend: bool, result: Result<(Vec<Item>, String), String> },
    Thumb { url: String, image: Option<egui::ColorImage> },
    Info { id: String, desc: String, license: String },
    Me { token: String, save: bool, result: Result<String, u16> },
    Progress(String),
    Done(Result<(PathBuf, String), String>),
}

pub struct Store {
    pub open: Option<Site>,
    query: String,
    sort: usize,
    cat: usize,
    filter: usize,
    gen: u64,
    trend: Vec<Item>,
    items: Vec<Item>,
    next: String,
    loading: bool,
    status: String,
    shown_query: String,
    thumbs: HashMap<String, Option<egui::TextureHandle>>,
    thumb_queue: Vec<String>,
    thumb_running: usize,
    detail: Option<Item>,
    info: Option<(String, String, String)>,
    token_input: String,
    user: String,
    downloading: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for Store {
    fn default() -> Self {
        let (tx, rx) = channel();
        Store {
            open: None,
            query: String::new(),
            sort: 0,
            cat: 0,
            filter: 0,
            gen: 0,
            trend: Vec::new(),
            items: Vec::new(),
            next: String::new(),
            loading: false,
            status: String::new(),
            shown_query: String::new(),
            thumbs: HashMap::new(),
            thumb_queue: Vec::new(),
            thumb_running: 0,
            detail: None,
            info: None,
            token_input: String::new(),
            user: String::new(),
            downloading: false,
            tx,
            rx,
        }
    }
}

impl Store {
    /// Opens a store window and loads its first page.
    pub fn open_site(&mut self, site: Site, token: &str) {
        if self.open != Some(site) {
            self.clear_results();
            self.sort = 0;
            self.query.clear();
        }
        self.open = Some(site);
        self.search(token);
        if site == Site::Sketchfab && !token.is_empty() && self.user.is_empty() {
            self.check_token(token.to_owned(), false);
        }
    }

    /// Self-check pictures without network: sample cards.
    pub fn selftest_fill(&mut self) {
        self.gen += 1;
        self.loading = false;
        self.status.clear();
        let sample = |i: usize| Item {
            id: format!("s{i}"),
            name: ["Titan TV man's Core V2", "Mecha robot", "Old house", "Sports car", "Dragon"][i % 5].into(),
            author: "Former Commander".into(),
            faces: "60.5K".into(),
            likes: "77".into(),
            views: "1.2K".into(),
            rigged: i.is_multiple_of(2),
            animated: i.is_multiple_of(3),
            ..Default::default()
        };
        self.trend = (0..5).map(sample).collect();
        self.items = (5..15).map(sample).collect();
        self.next = "https://api.sketchfab.com/v3/search?cursor=2".into();
    }

    fn close(&mut self) {
        self.open = None;
        self.detail = None;
        self.info = None;
        self.clear_results();
    }

    fn clear_results(&mut self) {
        self.gen += 1;
        self.trend.clear();
        self.items.clear();
        self.next.clear();
        self.thumbs.clear();
        self.thumb_queue.clear();
        self.loading = false;
        self.status.clear();
    }

    fn search(&mut self, _token: &str) {
        let Some(site) = self.open else { return };
        self.clear_results();
        let q = self.query.trim().to_owned();
        self.shown_query = q.clone();
        match site {
            Site::Sketchfab => {
                if q.is_empty() {
                    self.fetch(sf_url(&self.query_parts(""), "-likeCount", 10, true), true);
                }
                // With words: by relevance unless an order was chosen on purpose.
                let sort = if !q.is_empty() && self.sort == 0 { "" } else { SF_SORTS[self.sort].0 };
                self.fetch(sf_url(&self.query_parts(&q), sort, 24, false), false);
            }
            Site::Sfmlab => {
                let mut url = format!("{SM_API}?format=json&limit=24&offset=0&adult_content=false&order_by={}", SM_SORTS[self.sort].0);
                if !q.is_empty() {
                    url += &format!("&search_text={}", encode(&q));
                }
                self.fetch(url, false);
            }
        }
    }

    fn query_parts(&self, q: &str) -> SfQuery {
        SfQuery { q: q.to_owned(), cat: SF_CATS[self.cat].0.to_owned(), filter: self.filter }
    }

    fn fetch(&mut self, url: String, trend: bool) {
        let Some(site) = self.open else { return };
        if !trend {
            self.loading = true;
            self.status = tr("Searching…").to_owned();
        }
        let tx = self.tx.clone();
        let gen = self.gen;
        std::thread::spawn(move || {
            let result = get_json(&url, None).map_err(|(_, e)| e).map(|v| match site {
                Site::Sketchfab => parse_sketchfab(&v),
                Site::Sfmlab => parse_sfmlab(&v),
            });
            let _ = tx.send(Msg::Page { gen, trend, result });
        });
    }

    fn check_token(&mut self, token: String, save: bool) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = match get_json(&format!("{SF_API}/me"), Some(&token)) {
                Ok(v) => {
                    let name = s(&v, "displayName");
                    Ok(if name.is_empty() { s(&v, "username") } else { name })
                }
                Err((code, _)) => Err(code),
            };
            let _ = tx.send(Msg::Me { token, save, result });
        });
    }

    /// Loads card pictures a few at a time (big covers decode slowly).
    fn pump_thumbs(&mut self) {
        while self.thumb_running < 4 {
            let Some(url) = self.thumb_queue.pop() else { break };
            self.thumb_running += 1;
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let image = fetch_image(&url, 360);
                let _ = tx.send(Msg::Thumb { url, image });
            });
        }
    }

    fn want_thumb(&mut self, url: &str) {
        if url.is_empty() || self.thumbs.contains_key(url) {
            return;
        }
        self.thumbs.insert(url.to_owned(), None);
        self.thumb_queue.push(url.to_owned());
    }
}

struct SfQuery {
    q: String,
    cat: String,
    filter: usize,
}

fn sf_url(p: &SfQuery, sort: &str, count: usize, week: bool) -> String {
    let mut url = format!("{SF_API}/search?type=models&downloadable=true&count={count}");
    if !p.q.is_empty() {
        url += &format!("&q={}", encode(&p.q));
    }
    if !sort.is_empty() {
        url += &format!("&sort_by={sort}");
    }
    if week {
        url += "&date=7";
    }
    if !p.cat.is_empty() {
        url += &format!("&categories={}", p.cat);
    }
    match p.filter {
        1 => url += "&rigged=true",
        2 => url += "&animated=true",
        _ => {}
    }
    url
}

/// Percent-encoding for a query value (RFC 3986 unreserved kept as is).
fn encode(q: &str) -> String {
    let mut out = String::new();
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}

fn agent(secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(secs)).build()
}

/// GET → JSON. Errors carry the HTTP status (0 = no connection).
fn get_json(url: &str, token: Option<&str>) -> Result<Value, (u16, String)> {
    let mut req = agent(30).get(url);
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Token {t}"));
    }
    match req.call() {
        Ok(resp) => {
            let mut text = String::new();
            resp.into_reader()
                .take(8 * 1024 * 1024)
                .read_to_string(&mut text)
                .map_err(|e| (0, e.to_string()))?;
            serde_json::from_str(&text).map_err(|e| (0, e.to_string()))
        }
        Err(ureq::Error::Status(code, _)) => Err((code, format!("HTTP {code}"))),
        Err(e) => Err((0, e.to_string())),
    }
}

/// A picture made small (SFMLab covers can be 4000 px PNGs).
fn fetch_image(url: &str, max: u32) -> Option<egui::ColorImage> {
    if !url.starts_with("https://") {
        return None;
    }
    let resp = agent(30).get(url).call().ok()?;
    let mut bytes = Vec::new();
    resp.into_reader().take(20 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let img = if img.width().max(img.height()) > max { img.thumbnail(max, max) } else { img };
    let rgba = img.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned()
}

fn short_num(v: Option<f64>) -> String {
    match v {
        Some(n) if n >= 1e6 => format!("{:.1}M", n / 1e6),
        Some(n) if n >= 1e3 => format!("{:.1}K", n / 1e3),
        Some(n) => format!("{}", n as i64),
        None => String::new(),
    }
}

fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{} KB", ((mb * 1024.0) as u64).max(1))
    }
}

/// The smallest picture at least `min` px wide, else the biggest.
fn sf_thumb(m: &Value, min: f64) -> String {
    let Some(imgs) = m.pointer("/thumbnails/images").and_then(|x| x.as_array()) else { return String::new() };
    let (mut best, mut best_w, mut big, mut big_w) = (String::new(), f64::MAX, String::new(), 0.0);
    for im in imgs {
        let u = s(im, "url");
        let Some(w) = im.get("width").and_then(|x| x.as_f64()) else { continue };
        if u.is_empty() {
            continue;
        }
        if w >= min && w < best_w {
            best_w = w;
            best = u.clone();
        }
        if w > big_w {
            big_w = w;
            big = u;
        }
    }
    if best.is_empty() { big } else { best }
}

fn parse_sketchfab(v: &Value) -> (Vec<Item>, String) {
    let mut out = Vec::new();
    for m in v.get("results").and_then(|x| x.as_array()).into_iter().flatten() {
        let id = s(m, "uid");
        if id.is_empty() || m.get("isAgeRestricted").and_then(|x| x.as_bool()) == Some(true) {
            continue;
        }
        let user = m.get("user").cloned().unwrap_or(Value::Null);
        let mut author = s(&user, "displayName");
        if author.is_empty() {
            author = s(&user, "username");
        }
        let tags_rigged = m.get("tags").and_then(|x| x.as_array()).is_some_and(|t| {
            t.iter().any(|t| matches!(s(t, "slug").as_str(), "rigged" | "rig" | "rigged-character" | "riggedcharacter"))
        });
        let mut archives = Vec::new();
        let mut usdz = false;
        if let Some(a) = m.get("archives").and_then(|x| x.as_object()) {
            for kind in ["gltf", "glb", "source"] {
                if let Some(size) = a.get(kind).and_then(|x| x.get("size")).and_then(|x| x.as_f64()) {
                    archives.push((kind.to_owned(), size as u64));
                }
            }
            usdz = a.get("usdz").is_some_and(|x| !x.is_null());
        }
        out.push(Item {
            name: { let n = s(m, "name"); if n.is_empty() { "Model".into() } else { n } },
            author,
            thumb: sf_thumb(m, 200.0),
            big: sf_thumb(m, 500.0),
            faces: short_num(m.get("faceCount").and_then(|x| x.as_f64())),
            likes: short_num(m.get("likeCount").and_then(|x| x.as_f64())),
            views: String::new(),
            rigged: m.get("isRigged").and_then(|x| x.as_bool()) == Some(true) || tags_rigged,
            animated: m.get("animationCount").and_then(|x| x.as_f64()).is_some_and(|n| n > 0.0),
            archives,
            usdz,
            id,
        });
    }
    let next = s(v, "next");
    let next = if next.starts_with("https://api.sketchfab.com/") { next } else { String::new() };
    (out, next)
}

fn parse_sfmlab(v: &Value) -> (Vec<Item>, String) {
    let mut out = Vec::new();
    for m in v.get("results").and_then(|x| x.as_array()).into_iter().flatten() {
        let id = s(m, "uuid");
        if id.is_empty() || m.get("adult_content").and_then(|x| x.as_bool()) == Some(true) {
            continue;
        }
        let a = m.get("author").cloned().unwrap_or(Value::Null);
        let mut author = s(&a, "profile_name");
        if author.is_empty() {
            author = s(&a, "username");
        }
        // WebP / AVIF versions cannot be read here; the PNG / JPEG cover can.
        let cover = m.get("item_thumb").map(|t| s(t, "url")).unwrap_or_default();
        let low = cover.to_ascii_lowercase();
        let cover = if cover.starts_with("https://") && (low.ends_with(".png") || low.ends_with(".jpg") || low.ends_with(".jpeg")) { cover } else { String::new() };
        out.push(Item {
            name: { let n = s(m, "title"); if n.is_empty() { "Model".into() } else { n } },
            author,
            thumb: cover.clone(),
            big: cover,
            views: short_num(m.get("views").and_then(|x| x.as_f64())),
            id,
            ..Default::default()
        });
    }
    let next = s(v, "next");
    let next = if next.starts_with(SM_API) && next.contains("adult_content=false") { next } else { String::new() };
    (out, next)
}

/// Sketchfab download: asks for the file link with the token, saves it in
/// the app's Downloads folder and leaves a credit line for the licence.
fn sf_download(item: Item, kind: String, token: String, root: PathBuf, tx: Sender<Msg>) -> Result<(PathBuf, String), String> {
    let _ = tx.send(Msg::Progress(tr("Asking Sketchfab for the model…").to_owned()));
    let links = match get_json(&format!("{SF_API}/models/{}/download", item.id), Some(&token)) {
        Ok(v) => v,
        Err((401, _)) => return Err(tr("Sketchfab does not accept your token. Paste it again.").to_owned()),
        Err((403 | 404, _)) => return Err(tr("This model cannot be downloaded with your account.").to_owned()),
        Err((429, _)) => return Err(tr("Sketchfab asks to wait a little before another download.").to_owned()),
        Err((_, e)) => return Err(format!("{}: {e}", tr("Could not reach Sketchfab"))),
    };
    let link = |k: &str| links.get(k).map(|x| s(x, "url")).filter(|u| u.starts_with("https://"));
    let (url, ext) = match link(&kind) {
        Some(u) => (u, if kind == "glb" { "glb" } else { "zip" }),
        None => match (link("gltf"), link("glb")) {
            (Some(u), _) => (u, "zip"),
            (None, Some(u)) => (u, "glb"),
            _ => return Err(tr("Sketchfab gave no file for this model.").to_owned()),
        },
    };
    // Licence, for the credits.
    let mut license = String::new();
    let mut page = format!("https://sketchfab.com/3d-models/{}", item.id);
    if let Ok(info) = get_json(&format!("{SF_API}/models/{}", item.id), None) {
        if let Some(l) = info.get("license") {
            license = s(l, "fullName");
            if license.is_empty() {
                license = s(l, "label");
            }
        }
        let v = s(&info, "viewerUrl");
        if v.starts_with("https://") {
            page = v;
        }
    }
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let mut base = atlas_core::projects::clean_project_name(&item.name);
    if base.is_empty() {
        base = "sketchfab".into();
    }
    if kind == "source" {
        base += "_original";
    }
    let mut dest = root.join(format!("{base}.{ext}"));
    let mut n = 2;
    while dest.exists() {
        dest = root.join(format!("{base} {n}.{ext}"));
        n += 1;
    }
    let tmp = root.join(".sketchfab.part");
    let resp = agent(1800).get(&url).call().map_err(|e| format!("{}: {e}", tr("Download failed")))?;
    let total: u64 = resp.header("Content-Length").and_then(|x| x.parse().ok()).unwrap_or(0);
    let mut reader = resp.into_reader().take(2 * 1024 * 1024 * 1024);
    let mut file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let (mut got, mut last) = (0u64, std::time::Instant::now());
    loop {
        let n = reader.read(&mut buf).map_err(|e| { let _ = std::fs::remove_file(&tmp); format!("{}: {e}", tr("Download failed")) })?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| e.to_string())?;
        got += n as u64;
        if last.elapsed().as_millis() > 250 {
            last = std::time::Instant::now();
            let pct = match (got * 100).checked_div(total) { Some(p) => format!(" {p}%"), None => format!(" {}", size_text(got)) };
            let _ = tx.send(Msg::Progress(format!("{}{pct}", tr("Downloading…"))));
        }
    }
    drop(file);
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    let credit = format!("«{}» ({page}) · {}{}", item.name, item.author, if license.is_empty() { String::new() } else { format!(" · {license}") });
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(root.join(".creditos_sketchfab.txt")).ok();
    if let Some(f) = log.as_mut() {
        let _ = std::io::Write::write_all(f, format!("{credit}\n").as_bytes());
    }
    let toast = format!(
        "{}: {}{}. {}",
        tr("Model by"),
        item.author,
        if license.is_empty() { String::new() } else { format!(" · {license}") },
        tr("If you publish it, credit the author.")
    );
    Ok((dest, toast))
}

// ---------------------------------------------------------------------------
// UI

/// Draws the store windows (if open) and handles finished work.
pub fn show(app: &mut App, ctx: &egui::Context) {
    poll(app, ctx);
    let Some(site) = app.store.open else { return };
    store_window(app, ctx, site);
    if app.store.detail.is_some() {
        detail_window(app, ctx, site);
    }
    app.store.pump_thumbs();
    if app.store.loading || app.store.downloading || app.store.thumb_running > 0 || !app.store.thumb_queue.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn poll(app: &mut App, ctx: &egui::Context) {
    while let Ok(msg) = app.store.rx.try_recv() {
        let st = &mut app.store;
        match msg {
            Msg::Page { gen, trend, result } => {
                if gen != st.gen {
                    continue;
                }
                match result {
                    Ok((list, next)) => {
                        if trend {
                            st.trend = list;
                        } else {
                            st.loading = false;
                            st.items.extend(list);
                            st.next = next;
                            st.status = if st.items.is_empty() {
                                tr("No model found. Try other words (English usually finds more).").to_owned()
                            } else {
                                String::new()
                            };
                        }
                    }
                    Err(e) => {
                        if !trend {
                            st.loading = false;
                            log::warn!("store search: {e}");
                            st.status = tr("Could not search (is there internet?)").to_owned();
                        }
                    }
                }
            }
            Msg::Thumb { url, image } => {
                st.thumb_running = st.thumb_running.saturating_sub(1);
                if let (Some(img), true) = (image, st.thumbs.contains_key(&url)) {
                    let tex = ctx.load_texture(format!("store:{url}"), img, egui::TextureOptions::LINEAR);
                    st.thumbs.insert(url, Some(tex));
                }
            }
            Msg::Info { id, desc, license } => {
                if st.detail.as_ref().is_some_and(|d| d.id == id) {
                    st.info = Some((id, desc, license));
                }
            }
            Msg::Me { token, save, result } => match result {
                Ok(user) => {
                    st.user = user;
                    if save {
                        app.prefs.sketchfab_token = token;
                        app.store.token_input.clear();
                        app.toast(tr("Connected to Sketchfab"));
                    }
                }
                Err(401 | 403) => {
                    if save {
                        app.toast(tr("Sketchfab does not accept that token. Copy it again from Settings → Password & API."));
                    } else {
                        app.prefs.sketchfab_token.clear();
                        app.store.user.clear();
                    }
                }
                Err(_) => {
                    if save {
                        app.toast(tr("Could not reach Sketchfab"));
                    }
                }
            },
            Msg::Progress(p) => st.status = p,
            Msg::Done(result) => {
                st.downloading = false;
                st.status.clear();
                match result {
                    Ok((path, toast)) => {
                        app.store.close();
                        app.use_downloaded_model(&path);
                        app.toast(toast);
                    }
                    Err(e) => {
                        if e == tr("Sketchfab does not accept your token. Paste it again.") {
                            app.prefs.sketchfab_token.clear();
                            app.store.user.clear();
                        }
                        app.toast(e);
                    }
                }
            }
        }
    }
}

fn chip(ui: &mut egui::Ui, on: bool, text: &str) -> bool {
    ui.add(egui::Button::selectable(on, tr(text))).clicked()
}

fn store_window(app: &mut App, ctx: &egui::Context, site: Site) {
    let mut open = true;
    let title = match site {
        Site::Sketchfab => "Sketchfab",
        Site::Sfmlab => "SFMLab",
    };
    let win = egui::Window::new(title)
        .id(egui::Id::unique("atlas_store"))
        .open(&mut open)
        .default_size([920.0, 640.0])
        .collapsible(false);
    let token = app.prefs.sketchfab_token.clone();
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
        let accent = tokens::of(ui).accent;
        let mut search = false;
        ui.horizontal(|ui| {
            let hint = match site {
                Site::Sketchfab => tr("Search downloadable models (robot, car, house…)"),
                Site::Sfmlab => tr("Search SFMLab (characters, weapons, maps…)"),
            };
            let r = ui.add(egui::TextEdit::singleline(&mut app.store.query).hint_text(hint).desired_width((ui.available_width() - 110.0).max(120.0)));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                search = true;
            }
            if ui.button(RichText::new(tr("Search")).strong().color(accent)).clicked() {
                search = true;
            }
        });
        let mut sign_out = false;
        let st = &mut app.store;
        match site {
            Site::Sketchfab => {
                ui.horizontal_wrapped(|ui| {
                    for (i, (_, name)) in SF_CATS.iter().enumerate() {
                        if chip(ui, st.cat == i, name) {
                            st.cat = i;
                            search = true;
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for (i, (_, name)) in SF_SORTS.iter().enumerate() {
                        if chip(ui, st.sort == i, name) {
                            st.sort = i;
                            search = true;
                        }
                    }
                    ui.separator();
                    for (i, name) in SF_FILTERS.iter().enumerate() {
                        if chip(ui, st.filter == i, name) {
                            st.filter = i;
                            search = true;
                        }
                    }
                });
                ui.add_space(4.0);
                if token.is_empty() {
                    ui.label(RichText::new(tr("To download, Sketchfab asks for your API token (only once). It is at sketchfab.com → Settings → Password & API and is kept only on this device.")).weak());
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut st.token_input).password(true).hint_text(tr("Paste your Sketchfab API token here")).desired_width((ui.available_width() - 230.0).max(120.0)));
                        if ui.button(tr("Save")).clicked() {
                            let t = st.token_input.trim().to_owned();
                            if !t.is_empty() {
                                st.check_token(t, true);
                            }
                        }
                        if ui.button(tr("Where is my token?")).clicked() {
                            crate::platform::open_url(ctx, "https://sketchfab.com/settings/password");
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        let who = if st.user.is_empty() { tr("Sketchfab token saved: you can download.").to_owned() } else { format!("{} {}", tr("Connected to Sketchfab as"), st.user) };
                        ui.label(who);
                        if ui.button(tr("Sign out")).clicked() {
                            sign_out = true;
                        }
                    });
                }
            }
            Site::Sfmlab => {
                ui.horizontal_wrapped(|ui| {
                    for (i, (_, name)) in SM_SORTS.iter().enumerate() {
                        if chip(ui, st.sort == i, name) {
                            st.sort = i;
                            search = true;
                        }
                    }
                });
                ui.label(RichText::new(tr("To download, SFMLab asks you to sign in on its website: «Download» opens the model's page. Then import it in ATLAS (on PC, «Bring in models the browser downloads» in Downloads brings it in by itself).")).weak());
            }
        }
        if sign_out {
            app.prefs.sketchfab_token.clear();
            app.store.user.clear();
        }
        let st = &mut app.store;
        if search {
            st.search(&token);
        }
        if !st.status.is_empty() {
            ui.label(RichText::new(&st.status).color(accent));
        }
        ui.separator();
        let mut clicked: Option<Item> = None;
        let mut more = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let width = ui.available_width();
            let cols = if width >= 860.0 { 5 } else if width >= 600.0 { 4 } else if width >= 420.0 { 3 } else { 2 };
            let cw = ((width - 8.0 * (cols as f32 - 1.0)) / cols as f32).floor();
            if site == Site::Sketchfab && st.shown_query.is_empty() && !st.trend.is_empty() {
                ui.label(RichText::new(tr("TRENDING THIS WEEK")).strong());
                let trend = st.trend.clone();
                if let Some(it) = grid(ui, st, &trend, cols, cw, site) {
                    clicked = Some(it);
                }
                ui.add_space(8.0);
            }
            let heading = if st.shown_query.is_empty() {
                tr(match site { Site::Sketchfab => SF_SORTS[st.sort].1, Site::Sfmlab => SM_SORTS[st.sort].1 }).to_uppercase()
            } else {
                format!("{} «{}»", tr("Results for"), st.shown_query)
            };
            ui.label(RichText::new(heading).strong());
            let items = st.items.clone();
            if let Some(it) = grid(ui, st, &items, cols, cw, site) {
                clicked = Some(it);
            }
            if !st.next.is_empty() && !st.loading {
                ui.add_space(6.0);
                if ui.button(tr("Load more")).clicked() {
                    more = true;
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new(match site {
                Site::Sketchfab => tr("Models from sketchfab.com · respect each one's licence (most ask you to credit the author)."),
                Site::Sfmlab => tr("Models from sfmlab.com, without adult content · respect what each author asks."),
            }).weak().small());
        });
        if more {
            let url = st.next.clone();
            st.fetch(url, false);
        }
        if let Some(it) = clicked {
            st.info = None;
            if site == Site::Sketchfab {
                let tx = st.tx.clone();
                let id = it.id.clone();
                std::thread::spawn(move || {
                    let (mut desc, mut license) = (String::new(), String::new());
                    if let Ok(v) = get_json(&format!("{SF_API}/models/{id}"), None) {
                        desc = s(&v, "description").replace('\r', "").trim().to_owned();
                        if desc.chars().count() > 700 {
                            desc = desc.chars().take(700).collect::<String>() + "…";
                        }
                        if let Some(l) = v.get("license") {
                            let mut name = s(l, "label");
                            if name.is_empty() {
                                name = s(l, "fullName");
                            }
                            let req = s(l, "requirements");
                            if !name.is_empty() {
                                license = if req.is_empty() { name } else { format!("{name} — {req}") };
                            }
                        }
                    }
                    let _ = tx.send(Msg::Info { id, desc, license });
                });
            }
            st.want_thumb(&it.big);
            st.detail = Some(it);
        }
    });
    if !open {
        app.store.close();
    }
}

/// A grid of model cards; returns the one tapped.
fn grid(ui: &mut egui::Ui, st: &mut Store, items: &[Item], cols: usize, cw: f32, site: Site) -> Option<Item> {
    let mut clicked = None;
    let t = tokens::of(ui);
    for row in items.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for it in row {
                st.want_thumb(&it.thumb);
                let img_h = (cw * 0.62).round();
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(cw, img_h + 72.0), egui::Sense::click());
                let p = ui.painter_at(rect);
                let fill = if resp.hovered() { t.bg_hover } else { t.bg_elevated };
                p.rect_filled(rect, 10.0, fill);
                let img_rect = egui::Rect::from_min_size(rect.min + Vec2::splat(6.0), Vec2::new(cw - 12.0, img_h - 6.0));
                p.rect_filled(img_rect, 6.0, t.bg_well);
                if let Some(Some(tex)) = st.thumbs.get(&it.thumb) {
                    p.image(tex.id(), img_rect, cover_uv(tex.size_vec2(), img_rect.size()), egui::Color32::WHITE);
                }
                let mut bx = img_rect.min.x + 4.0;
                if it.rigged {
                    bx = badge(&p, bx, img_rect.min.y + 4.0, tr("With bones"), t.accent);
                }
                if it.animated {
                    badge(&p, bx, img_rect.min.y + 4.0, tr("Animated"), egui::Color32::from_rgb(217, 115, 38));
                }
                let x = rect.min.x + 10.0;
                let clip = |s: &str, n: usize| if s.chars().count() > n { s.chars().take(n).collect::<String>() + "…" } else { s.to_owned() };
                let chars = ((cw - 20.0) / 7.5).max(8.0) as usize;
                p.text(egui::pos2(x, img_rect.max.y + 8.0), egui::Align2::LEFT_TOP, clip(&it.name, chars), egui::FontId::proportional(14.0), t.ink_primary);
                p.text(egui::pos2(x, img_rect.max.y + 28.0), egui::Align2::LEFT_TOP, clip(&it.author, chars + 4), egui::FontId::proportional(12.0), t.ink_muted);
                let stats = match site {
                    Site::Sketchfab => {
                        let mut s = String::new();
                        if !it.faces.is_empty() {
                            s += &format!("{} {}", it.faces, tr("faces"));
                        }
                        if !it.likes.is_empty() {
                            s += &format!("  ·  {} {}", it.likes, tr("likes"));
                        }
                        s
                    }
                    Site::Sfmlab => if it.views.is_empty() { String::new() } else { format!("{} {}", it.views, tr("views")) },
                };
                p.text(egui::pos2(x, img_rect.max.y + 46.0), egui::Align2::LEFT_TOP, stats, egui::FontId::proportional(12.0), t.ink_muted);
                if resp.clicked() {
                    clicked = Some(it.clone());
                }
            }
        });
        ui.add_space(8.0);
    }
    clicked
}

/// Fills `frame` with the picture, cropping the sides (never stretched).
fn cover_uv(pic: Vec2, frame: Vec2) -> egui::Rect {
    let (pa, fa) = (pic.x / pic.y.max(1.0), frame.x / frame.y.max(1.0));
    if pa > fa {
        let u = fa / pa;
        egui::Rect::from_min_max(egui::pos2((1.0 - u) * 0.5, 0.0), egui::pos2((1.0 + u) * 0.5, 1.0))
    } else {
        let v = pa / fa;
        egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - v) * 0.5), egui::pos2(1.0, (1.0 + v) * 0.5))
    }
}

fn badge(p: &egui::Painter, x: f32, y: f32, text: &str, col: egui::Color32) -> f32 {
    let galley = p.layout_no_wrap(text.to_owned(), egui::FontId::proportional(12.0), egui::Color32::WHITE);
    let r = egui::Rect::from_min_size(egui::pos2(x, y), galley.size() + Vec2::new(14.0, 6.0));
    p.rect_filled(r, 7.0, col);
    p.galley(r.min + Vec2::new(7.0, 3.0), galley, egui::Color32::WHITE);
    r.max.x + 4.0
}

fn detail_window(app: &mut App, ctx: &egui::Context, site: Site) {
    let Some(it) = app.store.detail.clone() else { return };
    let mut open = true;
    let mut close = false;
    let win = egui::Window::new(it.name.clone())
        .id(egui::Id::unique("atlas_store_detail"))
        .open(&mut open)
        .default_size([560.0, 640.0])
        .collapsible(false);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
        let t = tokens::of(ui);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let w = ui.available_width();
            let h = (w * if site == Site::Sketchfab { 0.56 } else { 0.7 }).round();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, 8.0, t.bg_well);
            let tex = app.store.thumbs.get(&it.big).and_then(|x| x.as_ref()).or_else(|| app.store.thumbs.get(&it.thumb).and_then(|x| x.as_ref()));
            if let Some(tex) = tex {
                p.image(tex.id(), rect, cover_uv(tex.size_vec2(), rect.size()), egui::Color32::WHITE);
            }
            let mut bx = rect.min.x + 8.0;
            if it.rigged {
                bx = badge(&p, bx, rect.min.y + 8.0, tr("With bones"), t.accent);
            }
            if it.animated {
                badge(&p, bx, rect.min.y + 8.0, tr("Animated"), egui::Color32::from_rgb(217, 115, 38));
            }
            ui.add_space(6.0);
            ui.label(RichText::new(&it.name).strong().size(18.0));
            let mut sub = it.author.clone();
            if !it.faces.is_empty() {
                sub += &format!("  ·  {} {}", it.faces, tr("faces"));
            }
            if !it.likes.is_empty() {
                sub += &format!("  ·  {} {}", it.likes, tr("likes"));
            }
            if !it.views.is_empty() {
                sub += &format!("  ·  {} {}", it.views, tr("views"));
            }
            ui.label(RichText::new(sub).weak());
            match site {
                Site::Sketchfab => {
                    match app.store.info.as_ref().filter(|i| i.0 == it.id) {
                        Some((_, desc, license)) => {
                            if !license.is_empty() {
                                ui.label(RichText::new(format!("{}: {license}", tr("Licence"))).color(t.accent));
                            }
                            ui.add_space(4.0);
                            ui.label(if desc.is_empty() { tr("No description.").to_owned() } else { desc.clone() });
                        }
                        None => {
                            ui.label(RichText::new(tr("Loading description…")).weak());
                        }
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("Choose the format to download and import:")).strong());
                    let labels = [("gltf", "glTF (zip) · recommended"), ("glb", "GLB (a single file)"), ("source", "Original file (zip)")];
                    let mut offered = 0;
                    for (kind, label) in labels {
                        let size = it.archives.iter().find(|a| a.0 == kind).map(|a| a.1);
                        if size.is_none() && !it.archives.is_empty() {
                            continue;
                        }
                        offered += 1;
                        let text = match size {
                            Some(b) => format!("{}  ·  {}", tr(label), size_text(b)),
                            None => tr(label).to_owned(),
                        };
                        let busy = app.store.downloading;
                        if ui.add_enabled(!busy, egui::Button::new(RichText::new(text).strong()).min_size(Vec2::new(w, 40.0))).clicked() {
                            let token = app.prefs.sketchfab_token.clone();
                            if token.is_empty() {
                                app.toast(tr("To download, first paste your Sketchfab API token (in the Sketchfab window)."));
                                close = true;
                            } else {
                                app.store.downloading = true;
                                app.store.status = tr("Asking Sketchfab for the model…").to_owned();
                                let (tx, item, kind, root) = (app.store.tx.clone(), it.clone(), kind.to_owned(), crate::platform::downloads_dir());
                                std::thread::spawn(move || {
                                    let r = sf_download(item, kind, token, root, tx.clone());
                                    let _ = tx.send(Msg::Done(r));
                                });
                            }
                        }
                    }
                    if it.usdz {
                        ui.label(RichText::new(tr("USDZ (Apple's) also exists, but ATLAS does not open it.")).weak().small());
                    }
                    if offered == 0 {
                        ui.label(tr("Sketchfab offers no downloads for this model."));
                    }
                    if app.store.downloading && !app.store.status.is_empty() {
                        ui.label(RichText::new(&app.store.status).color(t.accent));
                    }
                    ui.label(RichText::new(tr("The original file can come from Blender, 3ds Max, Maya…: if it does not open, use glTF.")).weak().small());
                }
                Site::Sfmlab => {
                    ui.add_space(6.0);
                    ui.label(if crate::platform::is_mobile() {
                        tr("The model's page opens in the browser: sign in with your SFMLab account and download the file. Then open it in ATLAS with Import.")
                    } else {
                        tr("The model's page opens in the browser: sign in with your SFMLab account and download the file. With «Bring in models the browser downloads» on (Downloads), ATLAS brings it in by itself; otherwise open it with Import.")
                    });
                    ui.label(RichText::new(tr("SFM models (.mdl inside a .zip) open in ATLAS; .7z or .rar files must be unpacked first.")).weak().small());
                    ui.add_space(6.0);
                    if ui.add(egui::Button::new(RichText::new(tr("Download on SFMLab")).strong().color(t.accent)).min_size(Vec2::new(w, 40.0))).clicked() {
                        crate::platform::open_url(ctx, &format!("https://sfmlab.com/project/{}/", it.id));
                    }
                }
            }
            ui.add_space(6.0);
            if ui.add(egui::Button::new(tr("Cancel")).min_size(Vec2::new(w, 36.0))).clicked() {
                close = true;
            }
        });
    });
    if !open || close {
        app.store.detail = None;
        app.store.info = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sketchfab_results_parse_with_formats_bones_and_no_age_restricted() {
        let v: Value = serde_json::from_str(r#"{
            "next": "https://api.sketchfab.com/v3/search?cursor=2",
            "results": [
              {"uid":"a1","name":"Robot","user":{"displayName":"Ana"},
               "thumbnails":{"images":[{"url":"https://x/s.jpg","width":256},{"url":"https://x/b.jpg","width":1024},{"url":"https://x/m.jpg","width":640}]},
               "archives":{"gltf":{"size":2097152},"glb":{"size":1024},"usdz":{"size":5}},
               "animationCount":2,"faceCount":60500,"likeCount":77,"tags":[{"slug":"rigged"}]},
              {"uid":"a2","name":"Hidden","isAgeRestricted":true}
            ]}"#).unwrap();
        let (items, next) = parse_sketchfab(&v);
        assert_eq!(items.len(), 1);
        let it = &items[0];
        assert_eq!((it.id.as_str(), it.author.as_str()), ("a1", "Ana"));
        assert_eq!(it.thumb, "https://x/s.jpg");
        assert_eq!(it.big, "https://x/m.jpg");
        assert!(it.rigged && it.animated && it.usdz);
        assert_eq!(it.faces, "60.5K");
        assert_eq!(it.archives, vec![("gltf".to_string(), 2097152), ("glb".to_string(), 1024)]);
        assert_eq!(size_text(2097152), "2.0 MB");
        assert_eq!(next, "https://api.sketchfab.com/v3/search?cursor=2");
        // A «next» on another host is never followed.
        let (_, bad) = parse_sketchfab(&serde_json::json!({"next": "https://evil.example/x", "results": []}));
        assert!(bad.is_empty());
    }

    #[test]
    fn sfmlab_results_skip_adult_content_and_unreadable_covers() {
        let v: Value = serde_json::from_str(r#"{
            "next": "https://sfmlab.com/api/projects/list/?adult_content=false&format=json&limit=24&offset=24",
            "results": [
              {"uuid":"u1","title":"Combine","author":{"profile_name":"Cy","username":"cy"},"views":1199,"adult_content":false,
               "item_thumb":{"url":"https://thumbcdn.open3dlab.com/a/cover.png"}},
              {"uuid":"u2","title":"Nope","adult_content":true},
              {"uuid":"u3","title":"Webp","author":{"username":"w"},"item_thumb":{"url":"https://t/x.webp"}}
            ]}"#).unwrap();
        let (items, next) = parse_sfmlab(&v);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].author, "Cy");
        assert_eq!(items[0].views, "1.2K");
        assert_eq!(items[0].thumb, "https://thumbcdn.open3dlab.com/a/cover.png");
        assert_eq!(items[1].author, "w");
        assert!(items[1].thumb.is_empty());
        assert!(next.contains("offset=24"));
        let (_, unsafe_next) = parse_sfmlab(&serde_json::json!({"next": "https://sfmlab.com/api/projects/list/?offset=24", "results": []}));
        assert!(unsafe_next.is_empty(), "a page without the adult filter is never followed");
    }

    #[test]
    fn search_urls_are_encoded_and_filtered() {
        let p = SfQuery { q: "mecha godzilla & co".into(), cat: "characters-creatures".into(), filter: 1 };
        let u = sf_url(&p, "-likeCount", 24, true);
        assert!(u.contains("q=mecha%20godzilla%20%26%20co"));
        assert!(u.contains("&date=7") && u.contains("&rigged=true") && u.contains("categories=characters-creatures"));
        assert!(u.contains("downloadable=true"));
    }

    /// Real requests (network): `cargo test -p atlas3d live_store -- --ignored`.
    #[test]
    #[ignore]
    fn live_store_search_both_sites() {
        let p = SfQuery { q: String::new(), cat: "characters-creatures".into(), filter: 1 };
        let v = get_json(&sf_url(&p, "-likeCount", 12, true), None).expect("sketchfab");
        let (items, next) = parse_sketchfab(&v);
        assert!(!items.is_empty() && !next.is_empty());
        assert!(items.iter().all(|i| !i.thumb.is_empty() && !i.archives.is_empty()));
        eprintln!("sketchfab: {} · {} · {:?}", items[0].name, items[0].faces, items[0].archives);
        let v = get_json(&format!("{SM_API}?format=json&limit=24&offset=0&adult_content=false&order_by=-popularity&search_text=robot"), None).expect("sfmlab");
        let (items, next) = parse_sfmlab(&v);
        assert!(!items.is_empty() && !next.is_empty());
        eprintln!("sfmlab: {} · {} · {}", items[0].name, items[0].author, items[0].views);
        let v = get_json(&next, None).expect("sfmlab page 2");
        assert!(!parse_sfmlab(&v).0.is_empty());
    }

    #[test]
    fn covers_are_cropped_never_stretched() {
        let r = cover_uv(Vec2::new(200.0, 100.0), Vec2::new(100.0, 100.0));
        assert!((r.width() - 0.5).abs() < 1e-4 && (r.height() - 1.0).abs() < 1e-4);
        let r = cover_uv(Vec2::new(100.0, 200.0), Vec2::new(100.0, 100.0));
        assert!((r.height() - 0.5).abs() < 1e-4);
    }
}
