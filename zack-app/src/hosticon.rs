//! Per-host avatars: built-in icon kinds, custom image files and best-effort
//! website favicons.
//!
//! The desktop app shows an icon for every saved host. Its source comes from
//! `Host::icon`: a built-in kind name, a path to an image file, or nothing.
//! With nothing set the app guesses - an address that looks like a domain gets
//! its website favicon (downloaded once and cached), anything else gets a
//! server icon.
//!
//! Textures are decoded with the `image` crate and uploaded once. Favicon
//! downloads run on a background thread and never block the UI; a fallback
//! icon is drawn until the texture is ready.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Color32, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use zackssh::config::Host;

use crate::theme::Palette;
use crate::widgets::{self, Icon};

/// Built-in icon kinds a host can pick by name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconKind {
    Server,
    Linux,
    Windows,
    Apple,
    Router,
    Database,
    Cloud,
    Globe,
}

impl IconKind {
    /// All kinds, in picker order.
    pub const ALL: [IconKind; 8] = [
        IconKind::Server,
        IconKind::Linux,
        IconKind::Windows,
        IconKind::Apple,
        IconKind::Router,
        IconKind::Database,
        IconKind::Cloud,
        IconKind::Globe,
    ];

    /// Stable id stored in `hosts.toml`.
    pub fn id(self) -> &'static str {
        match self {
            IconKind::Server => "server",
            IconKind::Linux => "linux",
            IconKind::Windows => "windows",
            IconKind::Apple => "apple",
            IconKind::Router => "router",
            IconKind::Database => "database",
            IconKind::Cloud => "cloud",
            IconKind::Globe => "globe",
        }
    }

    /// Parse a stored id; `mac`/`macos`/`darwin` and a few aliases are accepted.
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "server" => Some(IconKind::Server),
            "linux" => Some(IconKind::Linux),
            "windows" | "win" => Some(IconKind::Windows),
            "apple" | "mac" | "macos" | "darwin" => Some(IconKind::Apple),
            "router" | "network" => Some(IconKind::Router),
            "database" | "db" => Some(IconKind::Database),
            "cloud" => Some(IconKind::Cloud),
            "globe" | "web" => Some(IconKind::Globe),
            _ => None,
        }
    }

    /// Human label for the picker.
    pub fn label(self) -> &'static str {
        match self {
            IconKind::Server => "Server",
            IconKind::Linux => "Linux",
            IconKind::Windows => "Windows",
            IconKind::Apple => "macOS",
            IconKind::Router => "Router",
            IconKind::Database => "Database",
            IconKind::Cloud => "Cloud",
            IconKind::Globe => "Website",
        }
    }

    /// The vector icon used to draw this kind.
    fn icon(self) -> Icon {
        match self {
            IconKind::Server => Icon::Server,
            IconKind::Linux => Icon::Linux,
            IconKind::Windows => Icon::Windows,
            IconKind::Apple => Icon::Apple,
            IconKind::Router => Icon::Router,
            IconKind::Database => Icon::Database,
            IconKind::Cloud => Icon::Cloud,
            IconKind::Globe => Icon::Globe,
        }
    }
}

/// Where a host's avatar comes from.
pub enum Source {
    /// A built-in vector icon.
    Kind(IconKind),
    /// A decoded texture, loaded from `key`. `fallback` is drawn until ready.
    Texture { key: String, fallback: IconKind },
}

/// Choose the icon source for `host` without any I/O.
pub fn resolve(host: &Host) -> Source {
    match host.icon.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => match IconKind::from_id(value) {
            Some(kind) => Source::Kind(kind),
            None => Source::Texture { key: file_key(value), fallback: IconKind::Server },
        },
        None => match favicon_domain(&host.address) {
            Some(domain) => {
                Source::Texture { key: favicon_key(&domain), fallback: IconKind::Server }
            }
            None => Source::Kind(IconKind::Server),
        },
    }
}

/// A domain worth fetching a favicon for, or `None` for IP literals and bare
/// names without a dot.
pub fn favicon_domain(address: &str) -> Option<String> {
    let host = address.trim().trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return None;
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() || host.parse::<std::net::Ipv6Addr>().is_ok() {
        return None;
    }
    let (_, tld) = host.rsplit_once('.')?;
    if tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()) {
        Some(host.to_ascii_lowercase())
    } else {
        None
    }
}

fn file_key(path: &str) -> String {
    format!("file:{path}")
}

fn favicon_key(domain: &str) -> String {
    format!("favicon:{domain}")
}

/// A finished background download.
struct Loaded {
    key: String,
    bytes: Option<Vec<u8>>,
}

/// Texture cache plus a background favicon downloader.
pub struct HostIcons {
    textures: HashMap<String, TextureHandle>,
    loading: HashSet<String>,
    failed: HashSet<String>,
    cache_dir: PathBuf,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
}

impl HostIcons {
    /// Create the cache, storing downloaded favicons under `cache_dir`.
    pub fn new(cache_dir: PathBuf) -> Self {
        let (tx, rx) = channel();
        Self {
            textures: HashMap::new(),
            loading: HashSet::new(),
            failed: HashSet::new(),
            cache_dir,
            tx,
            rx,
        }
    }

    /// Whether a favicon download is still in flight.
    pub fn is_loading(&self) -> bool {
        !self.loading.is_empty()
    }

    /// Process finished downloads and make sure every host's texture is queued.
    pub fn sync(&mut self, ctx: &egui::Context, hosts: &[Host]) {
        while let Ok(loaded) = self.rx.try_recv() {
            self.loading.remove(&loaded.key);
            match loaded.bytes.as_deref().and_then(decode) {
                Some(image) => {
                    if loaded.key.starts_with("favicon:") {
                        self.store_cache(&loaded.key, loaded.bytes.as_deref());
                    }
                    let texture =
                        ctx.load_texture(loaded.key.clone(), image, TextureOptions::LINEAR);
                    self.textures.insert(loaded.key, texture);
                }
                None => {
                    self.failed.insert(loaded.key);
                }
            }
        }
        for host in hosts {
            if let Source::Texture { key, .. } = resolve(host) {
                self.ensure(ctx, key);
            }
        }
    }

    /// Draw `host`'s avatar filling `rect`.
    pub fn paint(&self, painter: &Painter, rect: Rect, host: &Host, palette: &Palette) {
        match resolve(host) {
            Source::Kind(kind) => paint_kind(painter, rect, kind, palette),
            Source::Texture { key, fallback } => match self.textures.get(&key) {
                Some(texture) => paint_texture(painter, rect, texture, palette),
                None => paint_kind(painter, rect, fallback, palette),
            },
        }
    }

    fn ensure(&mut self, ctx: &egui::Context, key: String) {
        if self.textures.contains_key(&key)
            || self.loading.contains(&key)
            || self.failed.contains(&key)
        {
            return;
        }
        if let Some(domain) = key.strip_prefix("favicon:") {
            let cache = self.cache_path(domain);
            if let Ok(bytes) = std::fs::read(&cache)
                && let Some(image) = decode(&bytes)
            {
                let texture = ctx.load_texture(key.clone(), image, TextureOptions::LINEAR);
                self.textures.insert(key, texture);
                return;
            }
            self.loading.insert(key.clone());
            let tx = self.tx.clone();
            let domain = domain.to_owned();
            std::thread::spawn(move || {
                let bytes = fetch_favicon(&domain);
                let _ = tx.send(Loaded { key, bytes });
            });
        } else if let Some(path) = key.strip_prefix("file:") {
            match std::fs::read(path).ok().as_deref().and_then(decode) {
                Some(image) => {
                    let texture = ctx.load_texture(key.clone(), image, TextureOptions::LINEAR);
                    self.textures.insert(key, texture);
                }
                None => {
                    self.failed.insert(key);
                }
            }
        }
    }

    fn cache_path(&self, domain: &str) -> PathBuf {
        let mut name = String::with_capacity(domain.len() + 4);
        for ch in domain.chars() {
            if ch.is_ascii_alphanumeric() {
                name.push(ch);
            } else {
                name.push('_');
            }
        }
        name.push_str(".png");
        self.cache_dir.join(name)
    }

    fn store_cache(&self, key: &str, bytes: Option<&[u8]>) {
        let (Some(domain), Some(bytes)) = (key.strip_prefix("favicon:"), bytes) else {
            return;
        };
        if std::fs::create_dir_all(&self.cache_dir).is_err() {
            return;
        }
        // Re-encode to PNG so the cache is a single, well-defined format.
        let Ok(image) = image::load_from_memory(bytes) else {
            return;
        };
        let _ = image.save_with_format(self.cache_path(domain), image::ImageFormat::Png);
    }
}

fn paint_kind(painter: &Painter, rect: Rect, kind: IconKind, palette: &Palette) {
    painter.circle_filled(
        rect.center(),
        rect.width().min(rect.height()) * 0.5,
        palette.accent_soft,
    );
    widgets::paint_icon(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.56)),
        kind.icon(),
        palette.accent,
    );
}

fn paint_texture(painter: &Painter, rect: Rect, texture: &TextureHandle, palette: &Palette) {
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5;
    painter.circle_filled(center, radius, palette.raised);

    // Clip the image to the avatar circle with a textured triangle fan, mapping
    // the texture's inscribed circle onto the avatar.
    let segments = 48u32;
    let mut mesh = egui::Mesh { texture_id: texture.id(), ..Default::default() };
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: Pos2::new(0.5, 0.5),
        color: Color32::WHITE,
    });
    for i in 0..=segments {
        let angle = std::f32::consts::TAU * i as f32 / segments as f32;
        let (sin, cos) = angle.sin_cos();
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(center.x + cos * radius, center.y + sin * radius),
            uv: Pos2::new(0.5 + 0.5 * cos, 0.5 + 0.5 * sin),
            color: Color32::WHITE,
        });
    }
    for i in 0..segments {
        mesh.indices.extend_from_slice(&[0, i + 1, i + 2]);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Decode image bytes into an egui image, or `None` when unsupported.
fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    if size[0] == 0 || size[1] == 0 {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}

/// Best-effort favicon download. Returns raw image bytes on success.
fn fetch_favicon(domain: &str) -> Option<Vec<u8>> {
    for url in [format!("https://{domain}/favicon.ico"), format!("https://{domain}/favicon.png")] {
        let Ok(response) = minreq::get(&url).with_timeout(8).send() else {
            continue;
        };
        if response.status_code != 200 {
            continue;
        }
        let bytes = response.as_bytes();
        if !bytes.is_empty() && bytes.len() <= 512 * 1024 && decode(bytes).is_some() {
            return Some(bytes.to_vec());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use zackssh::config::{AuthConfig, Host};

    fn host_with_icon(address: &str, icon: Option<&str>) -> Host {
        Host {
            name: "test".to_owned(),
            address: address.to_owned(),
            port: 22,
            user: "root".to_owned(),
            auth: AuthConfig::Agent,
            theme: None,
            favorite: false,
            icon: icon.map(str::to_owned),
            password_enc: None,
        }
    }

    #[test]
    fn detects_domains_but_not_ip_literals() {
        assert_eq!(favicon_domain("example.com").as_deref(), Some("example.com"));
        assert_eq!(favicon_domain("Sub.Example.COM").as_deref(), Some("sub.example.com"));
        assert_eq!(favicon_domain("203.0.113.10"), None);
        assert_eq!(favicon_domain("::1"), None);
        assert_eq!(favicon_domain("localhost"), None);
        assert_eq!(favicon_domain("nas"), None);
    }

    #[test]
    fn explicit_kind_wins_over_domain() {
        let host = host_with_icon("example.com", Some("linux"));
        assert!(matches!(resolve(&host), Source::Kind(IconKind::Linux)));
    }

    #[test]
    fn file_path_becomes_a_texture_source() {
        let host = host_with_icon("10.0.0.1", Some("/tmp/icon.png"));
        match resolve(&host) {
            Source::Texture { key, .. } => assert_eq!(key, "file:/tmp/icon.png"),
            Source::Kind(_) => panic!("expected a texture source"),
        }
    }

    #[test]
    fn auto_uses_favicon_for_domains_and_server_otherwise() {
        let domain = host_with_icon("example.com", None);
        match resolve(&domain) {
            Source::Texture { key, .. } => assert_eq!(key, "favicon:example.com"),
            Source::Kind(_) => panic!("expected a favicon source"),
        }
        let ip = host_with_icon("10.0.0.1", None);
        assert!(matches!(resolve(&ip), Source::Kind(IconKind::Server)));
    }

    #[test]
    fn kind_ids_roundtrip() {
        for kind in IconKind::ALL {
            assert_eq!(IconKind::from_id(kind.id()), Some(kind));
        }
        assert_eq!(IconKind::from_id("MACOS"), Some(IconKind::Apple));
        assert_eq!(IconKind::from_id("nonsense"), None);
    }
}
