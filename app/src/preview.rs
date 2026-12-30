//! Debug builds only: `aux-universal.exe --preview [folder]` draws the flyout and the taskbar widget in
//! each of their states, from invented sample data, to PNG files, then exits. It starts no player,
//! adds no tray icon and touches no stored settings, so it can run beside a running copy. Used to
//! compare the build with the approved design.

use std::path::{Path, PathBuf};
use std::time::Instant;

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_numerics::Matrix3x2;

use crate::band;
use crate::gfx::{self, Gfx, Paint, Rgb, Theme};
use crate::glass::Sheet;
use crate::look::tr;
use crate::panel::{Act, Can, Flags, Img, Player, Playing, Status, Ui, View};

fn read(rt: &ID2D1RenderTarget) -> Result<(u32, Vec<u8>)> {
    unsafe {
        let ctx: ID2D1DeviceContext = rt.cast()?;
        let size = rt.GetPixelSize();
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: rt.GetPixelFormat(),
            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let copy = ctx.CreateBitmap(size, None, 0, &props)?;
        copy.CopyFromRenderTarget(None, rt, None)?;
        let m = copy.Map(D2D1_MAP_OPTIONS_READ)?;
        let rows = std::slice::from_raw_parts(m.bits, (m.pitch * size.height) as usize);
        let px = rows.chunks_exact(m.pitch as usize).flat_map(|r| &r[..size.width as usize * 4]).copied().collect();
        copy.Unmap()?;
        Ok((size.width, px))
    }
}

/// The previews' display scaling: 150%, or AUX_PREVIEW_SCALE (1 shows what a 100% screen does).
fn scale() -> f32 {
    static S: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *S.get_or_init(|| std::env::var("AUX_PREVIEW_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.5))
}

/// Invented sample players: program, song, artists, paused, and two colours for a made-up cover.
const PLAYERS: [(&str, &str, &str, bool, u32, u32); 7] = [
    ("BitChord", "Neon Hours", "Kaito Ren", false, 0x3B4A7A, 0xE0A458),
    ("Spotify", "Low Tide", "Halcyon", true, 0x7A5C4A, 0xF2D0A4),
    ("Spotifast", "Glass Coast", "The Morrow", true, 0x2F5D50, 0x9FD8C6),
    ("Microsoft Edge", "A video with a very long title that will not fit in the row", "Some Channel", true, 0x7A2E3B, 0xF28B82),
    ("Apple Music", "", "", true, 0x4A4A52, 0xC9C9D1),
    ("Media Player", "Paper Lanterns", "June Arden", true, 0x35506B, 0xA8C5E2),
    ("Firefox", "Slow Burn", "Mira Vale", true, 0x6B5B2E, 0xE8D27A),
];

/// A made-up square cover: one colour with a disc of another in the corner.
fn cover(c1: u32, c2: u32) -> Img {
    let n = 96u32;
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    let (cx, cy, r) = (n as f32 * 0.92, n as f32 * 0.92, n as f32 * 0.42);
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            let c = if d < r { c2 } else { c1 };
            px.extend_from_slice(&[(c & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, ((c >> 16) & 0xFF) as u8, 255]);
        }
    }
    Img { size: n, px, bmp: None, failed: None }
}

const ALL: Can = Can { toggle: true, prev: true, next: true, seek: true, shuffle: true, repeat: true, volume: true };

fn sample_ui() -> Ui {
    let mut ui = Ui::new(Flags { startup: true, band_text: true, ..Default::default() });
    ui.status = Status::Ready;
    ui.volume = 0.6;
    ui.scale = scale();
    ui.viewport = crate::panel::HEIGHT;
    let players = PLAYERS
        .iter()
        .enumerate()
        .map(|(i, &(name, title, artists, paused, c1, c2))| {
            // The last but one has no cover.
            let img = if i == 4 { String::new() } else { format!("sample:{i}") };
            ui.images.insert(img.clone(), cover(c1, c2));
            Player { id: format!("p{i}"), name: name.into(), title: title.into(), artists: artists.into(), img, paused }
        })
        .collect();
    ui.players = Some(players);
    ui
}

type State = (&'static str, fn(&mut Ui));

fn playing(paused: bool) -> Playing {
    Playing {
        active: true,
        paused,
        pos_ms: 84_000.0,
        dur_ms: 198_000.0,
        at: Instant::now(),
        shuffle: true,
        repeat: 0,
        ctx: "p0".into(),
        name: "Neon Hours".into(),
        artists: "Kaito Ren".into(),
        uri: "sample".into(),
        img: "sample:0".into(),
        can: ALL,
        by: Default::default(),
    }
}

/// A player that can only play, pause and skip forward, with no known length.
fn limited() -> Playing {
    Playing { dur_ms: 0.0, can: Can { toggle: true, next: true, ..Default::default() }, ..playing(false) }
}

/// Draws into a w × h (layout units) image and saves it as a PNG.
fn save(g: &Gfx, w: f32, h: f32, path: &Path, draw: impl FnOnce(&Paint)) -> Result<()> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let (pw, ph) = ((w * scale()).round() as u32, (h * scale()).round() as u32);
        let bmp = wic.CreateBitmap(pw, ph, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0 * scale(),
            dpiY: 96.0 * scale(),
            ..Default::default()
        };
        let rt = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        if let Ok(p) = Paint::new(&rt, g) {
            draw(&p);
        }
        rt.EndDraw(None, None)?;
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let Some(frame) = frame else { return Ok(()) };
        frame.Initialize(None)?;
        frame.SetSize(pw, ph)?;
        let mut fmt = GUID_WICPixelFormat32bppPBGRA;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WriteSource(&bmp, std::ptr::null())?;
        frame.Commit()?;
        enc.Commit()?;
    }
    Ok(())
}

fn flyout(g: &Gfx, dir: &Path, name: &str, dark: bool, setup: impl FnOnce(&mut Ui)) -> Result<()> {
    flyout_over(g, dir, name, dark, Desktop::Usual, setup)
}

/// What is behind a flyout made of glass.
#[derive(Clone, Copy)]
enum Desktop {
    /// A wallpaper with a document window partly behind the flyout.
    Usual,
    Plain(u32),
    /// A page of large text, black on white or the other way round.
    Text(bool),
}

impl Desktop {
    fn draw(self, p: &Paint, w: f32, h: f32, dark: bool) {
        match self {
            Desktop::Usual => {
                let (a, b, c, d) = if dark { (0x10243F, 0x5B2A6E, 0xE0785A, 0x2F7F8F) } else { (0x8FC6F0, 0xF3C6D8, 0xF7B267, 0x4F9DDB) };
                crate::look::gradient(p, gfx::rect(0.0, 0.0, w, h), Rgb(a), Rgb(b));
                p.circle(60.0, 330.0, 95.0, Rgb(c), 1.0);
                p.circle(330.0, 90.0, 80.0, Rgb(d), 1.0);
                p.fill(gfx::rect(150.0, 175.0, 260.0, 190.0), 8.0, Rgb(if dark { 0x1B1D22 } else { 0xFFFFFF }), 1.0);
                for i in 0..9 {
                    p.fill(gfx::rect(166.0, 193.0 + i as f32 * 18.0, 170.0 - (i % 3) as f32 * 28.0, 5.0), 2.5, Rgb(0x8A8F99), 0.8);
                }
            }
            Desktop::Plain(c) => p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, Rgb(c), 1.0),
            Desktop::Text(black) => {
                let (page, ink) = if black { (0xFFFFFF, 0) } else { (0, 0xFFFFFF) };
                p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, Rgb(page), 1.0);
                for i in 0..(h / 26.0) as i32 {
                    p.text("The quick brown fox jumps over the lazy dog", gfx::Font::Title, gfx::rect(-8.0 * (i % 4) as f32, i as f32 * 26.0, 700.0, 26.0), Rgb(ink), gfx::Align::Left, true);
                }
            }
        }
    }
}

fn flyout_over(g: &Gfx, dir: &Path, name: &str, dark: bool, desktop: Desktop, setup: impl FnOnce(&mut Ui)) -> Result<()> {
    let mut ui = sample_ui();
    setup(&mut ui);
    let t = Theme::new(dark, ui.flags.accent);
    let t = if ui.flags.theme == 3 { t.black() } else { t };
    let (w, h) = (crate::panel::WIDTH, crate::panel::HEIGHT);
    ui.viewport = h;
    let path = dir.join(format!("flyout-{name}-{}.png", if dark { "dark" } else { "light" }));
    if !ui.flags.glass {
        return save(g, w, h, &path, |p| {
            p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, t.bg, 1.0);
            ui.render(p, &t, Instant::now());
        });
    }
    let around = Sheet::around(scale()) as f32 / scale();
    save(g, w + around * 2.0, h + around * 2.0, &path, |p| {
        let (dw, dh) = (w + around * 2.0, h + around * 2.0);
        desktop.draw(p, dw, dh, dark);
        ui.sheet = sheet_of(p.rt, w, h);
        let place = Matrix3x2::translation(around, around);
        unsafe { p.rt.SetTransform(&place) };
        ui.render(p, &t, Instant::now());
        // Making the glass also makes its shadow, which in the app is a window under the flyout: so the
        // desktop and the shadow go down first, then the flyout again.
        if let Some((sw, _, px)) = ui.sheet.as_mut().and_then(|s| s.take_shadow()) {
            unsafe { p.rt.SetTransform(&Matrix3x2::identity()) };
            desktop.draw(p, dw, dh, dark);
            if let Some(b) = picture(p.rt, sw as u32, px.as_flattened()) {
                unsafe { p.rt.DrawBitmap(&b, None, 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None) };
            }
            unsafe { p.rt.SetTransform(&place) };
            ui.render(p, &t, Instant::now());
        }
        unsafe { p.rt.SetTransform(&Matrix3x2::identity()) };
    })
}

/// A sheet of glass over what is drawn so far, with room for its shadow around a w x h flyout.
fn sheet_of(rt: &ID2D1RenderTarget, w: f32, h: f32) -> Option<Sheet> {
    let (rw, px) = read(rt).ok()?;
    let m = Sheet::around(scale()) * 2;
    let (w, h) = ((w * scale()).round() as usize + m as usize, (h * scale()).round() as usize + m as usize);
    let rows = px.as_chunks::<4>().0.chunks_exact(rw as usize).take(h);
    Sheet::from(w, h, rows.flat_map(|r| &r[..w]).copied().collect())
}

/// A bitmap of BGRA pixels `w` wide, at the target's own scale.
fn picture(rt: &ID2D1RenderTarget, w: u32, px: &[u8]) -> Option<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0 * scale(),
        dpiY: 96.0 * scale(),
    };
    let size = D2D_SIZE_U { width: w, height: px.len() as u32 / 4 / w };
    unsafe { rt.CreateBitmap(size, Some(px.as_ptr() as *const _), w * 4, &props) }.ok()
}

/// One widget state: what plays, under the pointer, pressed, dragging, with text.
type WidgetState = (Playing, Option<band::Hit>, bool, bool, bool);

/// The widget in each state, side by side on a strip of taskbar.
fn widgets(g: &Gfx, dir: &Path, light: bool) -> Result<()> {
    let cell = band::width(band::Mode::Song, true) + 16.0;
    const N: usize = 10;
    let h = 48.0;
    let bar = if light { Rgb(0xF3F3F3) } else { Rgb(0x202020) };
    let path = dir.join(format!("widget-{}.png", if light { "light" } else { "dark" }));
    let img = cover(0x3B4A7A, 0xE0A458);
    save(g, cell * N as f32, h, &path, |p| {
        p.fill(gfx::rect(0.0, 0.0, cell * N as f32, h), 0.0, bar, 1.0);
        let bmp = gfx::bitmap(p.rt, img.size, &img.px);
        let states: [WidgetState; N] = [
            (playing(false), None, false, false, true),
            (Playing { name: "Somebody Else Entirely".into(), artists: "The Long Name Orchestra".into(), ..playing(true) }, None, false, false, true),
            (playing(false), Some(band::Hit::Toggle), false, false, true),
            (playing(false), Some(band::Hit::Toggle), true, false, true),
            (playing(false), Some(band::Hit::Open), true, false, true),
            (playing(false), None, false, true, true),
            (limited(), None, false, false, true),
            (Playing::default(), None, false, false, true),
            (playing(false), None, false, false, false),
            (Playing::default(), None, false, false, false),
        ];
        for (i, (now, hover, pressed, dragging, text)) in states.iter().enumerate() {
            let style = band::Style { light, accent: gfx::ACCENTS[0].0, text: *text };
            let shown = band::shown(now, "BitChord");
            let look = band::Look { style, mode: shown.mode, hover: *hover, pressed: hover.filter(|_| *pressed), dragging: *dragging };
            let w = band::width(shown.mode, *text);
            unsafe { p.rt.SetTransform(&Matrix3x2::translation(8.0 + i as f32 * cell, 0.0)) };
            band::paint(p, &look, now, bmp.as_ref(), &shown.title, &shown.sub, w, h);
        }
        unsafe { p.rt.SetTransform(&Matrix3x2::identity()) };
    })
}

/// `--preview bench`: the time to draw one flyout frame (players and player), as the panel
/// draws it, averaged over many frames.
fn bench(g: &Gfx) -> Result<()> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let (pw, ph) = ((crate::panel::WIDTH * scale()) as u32, (crate::panel::HEIGHT * scale()) as u32);
        let bmp = wic.CreateBitmap(pw, ph, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0 * scale(),
            dpiY: 96.0 * scale(),
            ..Default::default()
        };
        let rt = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let t = Theme::new(true, 0);
        {
            let name = "players";
            let mut ui = sample_ui();
            ui.now = playing(false);
            // AUX_LOOK=cover,glass turns on those choices.
            let look = std::env::var("AUX_LOOK").unwrap_or_default();
            ui.flags.cover_colour = look.contains("cover");
            ui.flags.glass = look.contains("glass");
            if ui.flags.glass {
                let m = Sheet::around(scale()) as usize * 2;
                let (w, h) = (pw as usize + m, ph as usize + m);
                let noise = (0..w * h).map(|i| ((i as u32).wrapping_mul(0x9E37_79B1) >> 8).to_le_bytes()).collect();
                ui.sheet = Sheet::from(w, h, noise);
                let t0 = Instant::now();
                rt.BeginDraw();
                if let Ok(p) = Paint::new(&rt, g) {
                    ui.render(&p, &t, Instant::now());
                }
                rt.EndDraw(None, None)?;
                println!("bench {name}: {:.1} ms for the first frame, which makes the glass", t0.elapsed().as_secs_f64() * 1000.0);
            }
            let frames = 200;
            let mut parts = [0f64; 2];
            for i in 0..frames + 10 {
                ui.hover = Some(Act::Player(i % 4));
                let t0 = Instant::now();
                rt.BeginDraw();
                rt.Clear(Some(&t.bg.f(1.0)));
                if let Ok(p) = Paint::new(&rt, g) {
                    ui.render(&p, &t, Instant::now());
                }
                let t1 = Instant::now();
                rt.EndDraw(None, None)?;
                if i >= 10 {
                    parts[0] += (t1 - t0).as_secs_f64();
                    parts[1] += t1.elapsed().as_secs_f64();
                }
            }
            let ms = |s: f64| s * 1000.0 / frames as f64;
            println!("bench {name}: {:.2} ms a frame ({:.2} ms building, {:.2} ms rasterising)", ms(parts[0] + parts[1]), ms(parts[0]), ms(parts[1]));
        }
    }
    Ok(())
}

pub fn run(dir: Option<&String>) {
    if dir.is_some_and(|d| d == "bench") {
        if let Ok(g) = Gfx::new() {
            if let Err(e) = bench(&g) {
                eprintln!("bench: {e}");
            }
        }
        return;
    }
    let dir = dir.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"..\.tmp\preview"));
    let _ = std::fs::create_dir_all(&dir);
    let Ok(g) = Gfx::new() else {
        eprintln!("preview: no Direct2D");
        return;
    };
    let mut results = Vec::new();
    results.push(flyout(&g, &dir, "black", true, |ui| {
        ui.flags.theme = 3;
        ui.now = playing(false);
    }));
    results.push(flyout(&g, &dir, "black-settings", true, |ui| {
        ui.flags.theme = 3;
        ui.view = View::Settings;
    }));
    for dark in [true, false] {
        results.push(flyout(&g, &dir, "playing", dark, |ui| ui.now = playing(false)));
        results.push(flyout(&g, &dir, "empty", dark, |ui| ui.players = Some(Vec::new())));
        results.push(flyout(&g, &dir, "limited", dark, |ui| ui.now = limited()));
        results.push(flyout(&g, &dir, "settings", dark, |ui| ui.view = View::Settings));
        results.push(widgets(&g, &dir, !dark));
        // The hardest desktops to read the glass over.
        let (against, text) = if dark { (0xFFFFFF, true) } else { (0, false) };
        for (name, desktop) in [("glass-plain", Desktop::Plain(against)), ("glass-text", Desktop::Text(text)), ("glass-yellow", Desktop::Plain(0xFFE000))] {
            results.push(flyout_over(&g, &dir, name, dark, desktop, |ui| {
                ui.now = playing(false);
                ui.flags.glass = true;
                ui.frosted = false;
            }));
        }
        // Other states in glass.
        let states: [State; 7] = [
            ("pressed", |ui| {
                (ui.glow, ui.touched) = (1.0, (150.0, 218.0));
                ui.hover = Some(Act::Player(3));
                ui.pressed = ui.hover;
                ui.toast = Some(tr("Couldn't change songs.", "No se pudo cambiar de canci\u{f3}n.").into());
            }),
            ("frosted", |ui| ui.frosted = true),
            ("scrolled", |ui| {
                ui.scroll = 65.0;
                ui.vol_open = true;
            }),
            ("focus", |ui| {
                ui.keyboard = true;
                ui.focus = Some(Act::Player(1));
            }),
            ("failed", |ui| {
                ui.status = Status::Failed;
                ui.players = None;
                ui.now = Playing::default();
            }),
            ("nothing", |ui| {
                ui.players = Some(Vec::new());
                ui.now = Playing::default();
            }),
            ("connecting", |ui| {
                ui.status = Status::Starting;
                ui.now = Playing::default();
                ui.players = None;
            }),
        ];
        for (name, setup) in states {
            results.push(flyout(&g, &dir, &format!("glass-{name}"), dark, |ui| {
                ui.now = playing(false);
                ui.flags.glass = true;
                ui.frosted = false;
                setup(ui);
            }));
        }
        // The cover's colour and the glass, apart and together, over blue, red and grey covers.
        for (name, cover_colour, glass, song) in [("cover", true, false, 0), ("glass", false, true, 0), ("both", true, true, 0), ("both-red", true, true, 3), ("both-grey", true, true, 4)] {
            let on = move |ui: &mut Ui| {
                // The player without a cover stands for the grey one.
                let img = if song == 4 { "sample:grey".to_string() } else { format!("sample:{song}") };
                ui.images.insert("sample:grey".into(), cover(0x4A4A52, 0xC9C9D1));
                ui.now = Playing { img, ..playing(false) };
                ui.flags.cover_colour = cover_colour;
                ui.flags.glass = glass;
                ui.frosted = false;
            };
            results.push(flyout(&g, &dir, name, dark, on));
            if song == 0 {
                results.push(flyout(&g, &dir, &format!("{name}-settings"), dark, |ui| {
                    on(ui);
                    ui.view = View::Settings;
                }));
            }
        }
    }
    results.push(flyout(&g, &dir, "nothing", true, |ui| ui.players = Some(Vec::new())));
    // Names as awkward as they can be.
    results.push(flyout(&g, &dir, "hard", true, |ui| {
        let names = ["Donaudampfschifffahrtsgesellschaftskapit\u{e4}nsm\u{fc}tze", "\u{1F3A7} \u{c9}t\u{e9} \u{e0} M\u{e1}laga \u{1F30A}", "\u{5E9}\u{5D9}\u{5E8}\u{5D9}\u{5DD}", "\u{591C}\u{306E}\u{30C9}\u{30E9}\u{30A4}\u{30D6} 2026"];
        for (p, n) in ui.players.iter_mut().flatten().zip(names) {
            p.title = n.into();
            p.artists = names.join(", ");
        }
        ui.now = Playing { name: names[0].into(), artists: names.join(", "), dur_ms: 36_754_000.0, ..playing(false) };
    }));
    results.push(flyout(&g, &dir, "accent-teal", false, |ui| {
        ui.flags.accent = 2;
        ui.now = playing(false);
        ui.now.repeat = 1;
    }));
    results.push(flyout(&g, &dir, "paused-hover", true, |ui| {
        ui.now = playing(true);
        ui.now.repeat = 2;
        ui.hover = Some(Act::Player(2));
    }));
    results.push(flyout(&g, &dir, "pressed", true, |ui| {
        ui.now = playing(false);
        ui.hover = Some(Act::Toggle);
        ui.pressed = ui.hover;
    }));
    results.push(flyout(&g, &dir, "pressed-row", false, |ui| {
        ui.now = playing(false);
        ui.hover = Some(Act::Player(2));
        ui.pressed = ui.hover;
    }));
    results.push(flyout(&g, &dir, "volume", false, |ui| {
        ui.now = playing(false);
        ui.vol_open = true;
        ui.hover = Some(Act::Volume);
    }));
    // The keyboard focus ring on a list row, the round play button and a settings choice.
    results.push(flyout(&g, &dir, "focus-row", true, |ui| {
        ui.now = playing(false);
        ui.keyboard = true;
        ui.focus = Some(Act::Player(1));
    }));
    results.push(flyout(&g, &dir, "focus-play", false, |ui| {
        ui.now = playing(false);
        ui.keyboard = true;
        ui.focus = Some(Act::Toggle);
    }));
    results.push(flyout(&g, &dir, "focus-settings", true, |ui| {
        ui.view = View::Settings;
        ui.keyboard = true;
        ui.focus = Some(Act::Theme(2));
    }));
    results.push(flyout(&g, &dir, "connecting", true, |ui| {
        ui.status = Status::Starting;
        ui.players = None;
    }));
    let failed = results.iter().filter(|r| r.is_err()).count();
    for e in results.iter().filter_map(|r| r.as_ref().err()) {
        eprintln!("preview: {e}");
    }
    println!("preview: {} images in {}, {failed} failed", results.len() - failed, dir.display());
}
