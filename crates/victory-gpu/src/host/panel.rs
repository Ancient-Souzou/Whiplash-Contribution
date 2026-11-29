//! Diagnostics: the run's numbers on the picture (`VICTORY_PANEL=1`; off by
//! default; F1 shows and hides it while our window has the focus): a very
//! wide, low dark strip centred at the top of the picture: six sections side
//! by side (frame rate, the run's mean in the world, card, CPU, picture,
//! pipeline), under them the frame-time line, the run's clock and the
//! per-core CPU bars, so that a screenshot carries them. Made again four
//! times a second from the counters of the frame-rate
//! line, memory and textures; a frame itself only copies the box out of a
//! buffer in the card's memory onto the swap chain's buffer.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_DELETE, VK_F1};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::{Host, HostList, transition};

/// How often the overlay redraws its buffer.
const EVERY: Duration = Duration::from_millis(250);

/// The letters of one size: bundled DejaVu Sans Mono Bold drawn smooth by
/// `panel-font\Make-PanelFont.ps1`, a cell a character from 32 to 126 and a
/// byte of coverage a pixel (`*` is the dot between a line's parts, `^` the
/// multiplication sign).
struct Font {
    w: usize,
    h: usize,
    cells: &'static [u8],
}

const fn font(bytes: &'static [u8]) -> Font {
    let (head, cells) = bytes.split_at(4);
    let (w, h) = (head[0] as usize | (head[1] as usize) << 8, head[2] as usize | (head[3] as usize) << 8);
    assert!(cells.len() == w * h * 95);
    Font { w, h, cells }
}

static FONTS: [Font; 5] = [
    font(include_bytes!("panel-font/17.bin")),
    font(include_bytes!("panel-font/20.bin")),
    font(include_bytes!("panel-font/22.bin")),
    font(include_bytes!("panel-font/30.bin")),
    font(include_bytes!("panel-font/46.bin")),
];

/// The sizes of the panel's letters: its lines, a section's name, the run's
/// clock, the large numbers, the frame rate.
#[derive(Clone, Copy)]
enum Size {
    Small,
    Head,
    Clock,
    Mid,
    Big,
}

impl Size {
    /// A character's width.
    fn wide(self) -> u32 {
        FONTS[self as usize].w as u32
    }

    /// A character's cell's height.
    fn high(self) -> u32 {
        FONTS[self as usize].h as u32
    }
}

/// The radius of the box's round corners.
const ROUND: u32 = 12;

/// How far the box begins in from its side in `row`, counted from its top or
/// its bottom: its corners are round (the picture shows there; a frame copies
/// the box's rows that much narrower).
fn inset(row: u32) -> u32 {
    if row >= ROUND {
        return 0;
    }
    let dy = (ROUND - row) as f32 - 0.5;
    ROUND - ((ROUND * ROUND) as f32 - dy * dy).sqrt().round() as u32
}

/// Logical canvas dimensions (1x at <=1600p, 2x at 4K).
const BASE_W: u32 = 2148;
const BASE_H: u32 = 146;

/// Draws a frame from which a span counts as the world's (as `capture`'s first world frame;
/// `VICTORY_PANEL_WORLD_DRAWS`): menus and loading screens run a few dozen.
fn world_draws() -> f64 {
    static AT: OnceLock<f64> = OnceLock::new();
    *AT.get_or_init(|| std::env::var("VICTORY_PANEL_WORLD_DRAWS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(500.0))
}

/// Seconds from the game's start in which no span counts for the run's rates
/// (`VICTORY_PANEL_SETTLE_S`; 60: the game loads).
fn settle_s() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| std::env::var("VICTORY_PANEL_SETTLE_S").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60))
}

/// How many recent frames the live frame-time graph keeps.
const HISTORY: usize = 440;

/// The texts are put into one of these in turn: the card reads the others,
/// at most a second old.
const UPLOADS: usize = 4;

// Palette (sRGB 0..255).
const BG: [u8; 3] = [12, 14, 18];
const BORDER: [u8; 3] = [50, 56, 68];
const BAR_BG: [u8; 3] = [34, 38, 46];
const BAR_FILL_LO: [u8; 3] = [88, 212, 232];
const BAR_FILL_HI: [u8; 3] = [116, 178, 252];
const LABEL: [u8; 3] = [88, 212, 232];
const PURPLE: [u8; 3] = [200, 140, 250];
const WHITE: [u8; 3] = [240, 243, 248];
const MUTED: [u8; 3] = [170, 178, 192];
const SEP: [u8; 3] = [96, 104, 118];
const GREEN: [u8; 3] = [138, 236, 72];
const YELLOW: [u8; 3] = [245, 208, 66];
const ORANGE: [u8; 3] = [246, 134, 54];
const RED: [u8; 3] = [242, 76, 66];

fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_PANEL"))
}

/// Whether it is shown now.
fn shown() -> &'static AtomicBool {
    static SHOWN: OnceLock<AtomicBool> = OnceLock::new();
    SHOWN.get_or_init(|| AtomicBool::new(asked()))
}

/// The key that shows and hides the panel: F1 (F3 until 2026-11-28: the user's wish).
static HIDE: (u16, AtomicBool) = (VK_F1, AtomicBool::new(false));
/// The key that starts the run's rates (AVERAGE, MIN, MAX) again: Del (the user, 2026-11-29).
static AGAIN: (u16, AtomicBool) = (VK_DELETE, AtomicBool::new(false));

/// The key was pressed since the last call, with one of our windows in front.
fn pressed(key: &(u16, AtomicBool)) -> bool {
    // SAFETY: a plain query.
    let down = unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0;
    if key.1.swap(down, Ordering::Relaxed) || !down {
        return false;
    }
    let mut process = 0;
    // SAFETY: plain queries; room for the answer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

/// The box's size in pixels.
const fn size(scale: u32) -> (u32, u32) {
    (BASE_W * scale, BASE_H * scale)
}

/// Integer scale for the swap-chain height: 1x (`VICTORY_PANEL_SCALE=2`: 2x at 4K, as before;
/// at 4K 2x covered about a quarter of the picture's width and a third of its height).
fn scale(height: u32) -> u32 {
    static TWICE: OnceLock<bool> = OnceLock::new();
    let twice = *TWICE.get_or_init(|| std::env::var("VICTORY_PANEL_SCALE").is_ok_and(|v| v.trim() == "2"));
    if twice && height >= 1800 { 2 } else { 1 }
}

/// A share of the picture from setting `name` (0 to 1), or `default`.
fn share(name: &str, default: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or(default, |v| v.clamp(0.0, 1.0))
}

/// Where the box's top edge goes, as a share of the picture's height (`VICTORY_PANEL_Y`, 0 to 1;
/// default 0: the top). Kept inside the picture.
fn top_share() -> f32 {
    static AT: OnceLock<f32> = OnceLock::new();
    *AT.get_or_init(|| share("VICTORY_PANEL_Y", 0.0))
}

/// Where the box's left edge goes, as a share of the picture's width (`VICTORY_PANEL_X`, 0 to 1),
/// if asked; not set, the box is centred. Kept inside the picture.
fn left_share() -> Option<f32> {
    static AT: OnceLock<Option<f32>> = OnceLock::new();
    *AT.get_or_init(|| std::env::var_os("VICTORY_PANEL_X").map(|_| share("VICTORY_PANEL_X", 0.0)))
}

/// The box's top row in a picture `height` high, for a box `h` high.
fn top_row(height: u32, h: u32) -> u32 {
    ((height as f32 * top_share()) as u32).min(height.saturating_sub(h))
}

/// The box's left column in a picture `width` wide, for a box `w` wide.
fn left_col(width: u32, w: u32) -> u32 {
    match left_share() {
        Some(at) => ((width as f32 * at) as u32).min(width.saturating_sub(w)),
        None => width.saturating_sub(w) / 2,
    }
}

/// Bytes per pixel for a supported swap-chain format.
pub(super) fn bpp(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Some(8),
        _ => None,
    }
}

/// IEEE 754 binary16 encoding for a non-negative float in `[0, 1]`.
fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let mant = bits & 0x7f_ffff;
    if exp < -14 {
        return 0;
    }
    let h_exp = ((exp + 15).clamp(0, 31) as u16) << 10;
    let h_mant = (mant >> 13) as u16;
    h_exp | h_mant
}

/// Encodes an RGB colour into `dst` (length == `bpp(format)`).
pub(super) fn encode(format: DXGI_FORMAT, [r, g, b]: [u8; 3], dst: &mut [u8]) {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM => dst[..4].copy_from_slice(&[r, g, b, 0xFF]),
        DXGI_FORMAT_B8G8R8A8_UNORM => dst[..4].copy_from_slice(&[b, g, r, 0xFF]),
        DXGI_FORMAT_R10G10B10A2_UNORM => {
            let r10 = (u32::from(r) * 1023 / 255) & 0x3FF;
            let g10 = (u32::from(g) * 1023 / 255) & 0x3FF;
            let b10 = (u32::from(b) * 1023 / 255) & 0x3FF;
            let word = r10 | (g10 << 10) | (b10 << 20) | (0x3 << 30);
            dst[..4].copy_from_slice(&word.to_le_bytes());
        }
        DXGI_FORMAT_R16G16B16A16_FLOAT => {
            let to_h = |c: u8| {
                let s = f32::from(c) / 255.0;
                // Linearize roughly for HDR/scRGB swap chains.
                f32_to_f16(s * s)
            };
            dst[0..2].copy_from_slice(&to_h(r).to_le_bytes());
            dst[2..4].copy_from_slice(&to_h(g).to_le_bytes());
            dst[4..6].copy_from_slice(&to_h(b).to_le_bytes());
            dst[6..8].copy_from_slice(&0x3C00u16.to_le_bytes());
        }
        _ => {}
    }
}

/// Simple RGB software canvas in logical coordinates (`BASE_W x BASE_H`).
struct Canvas {
    w: usize,
    h: usize,
    rgb: Vec<[u8; 3]>,
}

impl Canvas {
    fn new(w: u32, h: u32, fill: [u8; 3]) -> Canvas {
        Canvas { w: w as usize, h: h as usize, rgb: vec![fill; (w * h) as usize] }
    }

    fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: [u8; 3]) {
        let x1 = (x + w).min(self.w as u32) as usize;
        let y1 = (y + h).min(self.h as u32) as usize;
        for yy in (y as usize).min(y1)..y1 {
            self.rgb[yy * self.w + (x as usize).min(x1)..yy * self.w + x1].fill(color);
        }
    }

    fn border(&mut self, x: u32, y: u32, w: u32, h: u32, color: [u8; 3]) {
        if w == 0 || h == 0 {
            return;
        }
        self.rect(x, y, w, 1, color);
        self.rect(x, y + h - 1, w, 1, color);
        self.rect(x, y, 1, h, color);
        self.rect(x + w - 1, y, 1, h, color);
    }

    /// Draws `text` with its cells' top left corner at `(x, y)`, smooth over
    /// what is there. Returns the ending `x` coordinate.
    fn text(&mut self, mut x: u32, y: u32, size: Size, color: [u8; 3], text: &str) -> u32 {
        let font = &FONTS[size as usize];
        for ch in text.bytes() {
            let ch = if (32..=126).contains(&ch) { ch } else { b'?' };
            let cell = &font.cells[(ch - 32) as usize * font.w * font.h..][..font.w * font.h];
            for (row, line) in cell.chunks_exact(font.w).enumerate() {
                let yy = y as usize + row;
                if yy >= self.h {
                    break;
                }
                for (col, &cover) in line.iter().enumerate() {
                    let xx = x as usize + col;
                    if cover == 0 || xx >= self.w {
                        continue;
                    }
                    let at = &mut self.rgb[yy * self.w + xx];
                    for (was, &is) in at.iter_mut().zip(&color) {
                        *was = ((u32::from(*was) * (255 - u32::from(cover)) + u32::from(is) * u32::from(cover) + 127) / 255) as u8;
                    }
                }
            }
            x += font.w as u32;
        }
        x
    }

    /// Draws `parts` one after the other, centred in the `w` columns from `x`;
    /// a `*` in them is a dot in `SEP`.
    fn centred(&mut self, (x, w): (u32, u32), y: u32, size: Size, parts: &[(&str, [u8; 3])]) {
        let chars: usize = parts.iter().map(|p| p.0.len()).sum();
        let mut at = x + w.saturating_sub(chars as u32 * size.wide()) / 2;
        for &(text, color) in parts {
            for (i, part) in text.split('*').enumerate() {
                if i > 0 {
                    at = self.text(at, y, size, SEP, "*");
                }
                at = self.text(at, y, size, color, part);
            }
        }
    }

    /// The box's edge around its round corners.
    fn round(&mut self) {
        let (w, h) = (self.w as u32, self.h as u32);
        for row in 1..ROUND {
            let from = inset(row);
            let to = inset(row - 1).max(from + 1);
            for y in [row, h - 1 - row] {
                self.rect(from, y, to - from, 1, BORDER);
                self.rect(w - to, y, to - from, 1, BORDER);
            }
        }
    }

    /// A bar `share` (0 to 1) full.
    fn meter(&mut self, x: u32, y: u32, w: u32, h: u32, share: f32, fill: [u8; 3]) {
        self.rect(x, y, w, h, BAR_BG);
        self.rect(x, y, (share.clamp(0.0, 1.0) * w as f32).round() as u32, h, fill);
    }

    /// Packs the logical canvas scaled by `scale` into swap-chain bytes.
    fn pack(&self, scale: u32, format: DXGI_FORMAT, pitch: usize) -> Vec<u8> {
        let bytes = bpp(format).unwrap_or(4);
        let s = scale as usize;
        let out_h = self.h * s;
        let mut out = vec![0u8; pitch * out_h];
        let mut enc = [0u8; 8];
        for y in 0..self.h {
            let top = (y * s) * pitch;
            for x in 0..self.w {
                encode(format, self.rgb[y * self.w + x], &mut enc[..bytes]);
                for i in 0..s {
                    let at = top + (x * s + i) * bytes;
                    out[at..at + bytes].copy_from_slice(&enc[..bytes]);
                }
            }
            for i in 1..s {
                out.copy_within(top..top + pitch, top + i * pitch);
            }
        }
        out
    }
}

/// Private committed bytes of the current process.
fn process_private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PagefileUsage as u64
}

/// CPU brand name from CPUID (`0x80000002..=0x80000004`), trimmed.
fn cpu_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        #[cfg(target_arch = "x86_64")]
        {
            let mut raw = [0u8; 48];
            for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
                let r = std::arch::x86_64::__cpuid(leaf);
                raw[i * 16..i * 16 + 4].copy_from_slice(&r.eax.to_le_bytes());
                raw[i * 16 + 4..i * 16 + 8].copy_from_slice(&r.ebx.to_le_bytes());
                raw[i * 16 + 8..i * 16 + 12].copy_from_slice(&r.ecx.to_le_bytes());
                raw[i * 16 + 12..i * 16 + 16].copy_from_slice(&r.edx.to_le_bytes());
            }
            let s = String::from_utf8_lossy(&raw);
            let clean = s
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .replace("(R)", "")
                .replace("(TM)", "")
                .replace("(tm)", "")
                .replace("8-Core Processor", "")
                .replace("16-Core Processor", "")
                .replace("12-Core Processor", "")
                .replace("6-Core Processor", "")
                .replace("Processor", "");
            // ("13th Gen Intel Core i7-13700K": the generation is in the number.)
            let clean = clean.split_once(" Gen ").map_or(clean.as_str(), |(_, name)| name);
            clean.split_whitespace().collect::<Vec<_>>().join(" ")
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            "CPU".to_owned()
        }
    })
}

/// Adapter name and dedicated VRAM size from DXGI, queried once.
fn gpu_info(host: &Host) -> &'static (String, u64) {
    static INFO: OnceLock<(String, u64)> = OnceLock::new();
    INFO.get_or_init(|| {
        let Some(adapter) = host.adapter.as_ref() else {
            return ("GPU".to_owned(), 0);
        };
        // SAFETY: plain DXGI descriptor query.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            return ("GPU".to_owned(), 0);
        };
        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]).trim().to_owned();
        (if name.is_empty() { "GPU".to_owned() } else { name }, desc.DedicatedVideoMemory as u64)
    })
}

/// System RAM: `(used_phys, total_phys, used_commit, total_commit)` in bytes.
fn system_memory() -> (u64, u64, u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain sized query.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return (0, 0, 0, 0);
    }
    (
        m.ullTotalPhys.saturating_sub(m.ullAvailPhys),
        m.ullTotalPhys,
        m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile),
        m.ullTotalPageFile,
    )
}

/// Per-logical-CPU utilization tracker via `NtQuerySystemInformation(8)`.
#[derive(Default)]
struct CpuMeter {
    prev: Vec<(i64, i64)>,
    total_pct: f32,
    cores_pct: Vec<f32>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SysProcPerfInfo {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
    _pad: u32,
}

impl CpuMeter {
    fn sample(&mut self) {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        type NtQuery = unsafe extern "system" fn(u32, *mut u8, u32, *mut u32) -> i32;
        static FN: OnceLock<Option<NtQuery>> = OnceLock::new();
        let query = *FN.get_or_init(|| unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            if ntdll.is_null() {
                return None;
            }
            let p = GetProcAddress(ntdll, c"NtQuerySystemInformation".as_ptr().cast())?;
            Some(std::mem::transmute::<_, NtQuery>(p))
        });
        let Some(query) = query else { return };
        let n = std::thread::available_parallelism().map_or(8, |n| n.get()).min(64);
        let mut buf = vec![SysProcPerfInfo::default(); n];
        let mut ret = 0u32;
        // SystemProcessorPerformanceInformation = 8.
        let status = unsafe {
            query(8, buf.as_mut_ptr().cast(), (buf.len() * size_of::<SysProcPerfInfo>()) as u32, &mut ret)
        };
        if status < 0 {
            return;
        }
        let count = (ret as usize / size_of::<SysProcPerfInfo>()).min(buf.len());
        if count == 0 {
            return;
        }
        let now: Vec<(i64, i64)> = buf[..count].iter().map(|p| (p.idle, p.kernel + p.user)).collect();
        if self.prev.len() == count {
            self.cores_pct.clear();
            let mut sum = 0.0f32;
            for (&(pi, pt), &(ni, nt)) in self.prev.iter().zip(&now) {
                // (The kernel's times of a core can come back smaller than
                // the last sample's: the bound was then below 0 and `clamp`
                // panicked, ending the run, 2026-11-26.)
                let span = (nt - pt).max(1);
                let dt = span as f32;
                let di = (ni - pi).clamp(0, span) as f32;
                let busy = ((1.0 - di / dt) * 100.0).clamp(0.0, 100.0);
                self.cores_pct.push(busy);
                sum += busy;
            }
            self.total_pct = sum / count as f32;
        }
        self.prev = now;
    }
}

/// The counters read for it. They grow, and go back to 0 with the frame-rate
/// line (right behind a look of ours).
#[derive(Clone, Copy, Default)]
struct Counters([u64; COUNTERS]);

const COUNTERS: usize = 16;

impl Counters {
    fn now() -> Counters {
        use super::{CARD_CLOCK_US, COPY_BACK, LATE_STATS, PREPARING};
        let get = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        let record_ns = crate::copystat::peek(crate::copystat::C::RecordNs);
        #[cfg(not(feature = "diagnostics"))]
        let record_ns = 0;
        Counters([
            super::worked(),
            get(&CARD_CLOCK_US[0]),
            get(&CARD_CLOCK_US[1]),
            get(&CARD_CLOCK_US[2]),
            get(&PREPARING[3]),
            get(&COPY_BACK[0]),
            get(&COPY_BACK[1]),
            get(&crate::shadow::CARD_STATS[0]),
            crate::draw::dropped_now(),
            record_ns,
            crate::draw::drawn(),
            // (After DexNom's diagnostics box: CPU preparing and copy-back
            // time; and for the whole-world bursts: waits for the card, their
            // time, pages of title memory put in under the card's work.)
            get(&PREPARING[0]) + get(&PREPARING[2]),
            get(&LATE_STATS[1]),
            get(&LATE_STATS[12]),
            crate::shadow::merged_peek(),
            get(&COPY_BACK[0]),
        ])
    }

    /// What came since `before`, per frame.
    fn since(self, before: Counters, frames: f64) -> [f64; COUNTERS] {
        let mut out = [0.0; COUNTERS];
        for (i, out) in out.iter_mut().enumerate() {
            let (was, is) = (before.0[i], self.0[i]);
            *out = if is >= was { is - was } else { is } as f64 / frames;
        }
        out
    }
}

/// Snapshot of data rendered onto the HUD canvas.
struct Snapshot {
    fps: f64,
    /// The run's lowest, mean and highest frame rate in the world so far (of the texts'
    /// quarter seconds), once there was one.
    run_fps: Option<[f64; 3]>,
    /// Why the span just over did not count for them (empty: it did): what
    /// stands in the mean's place, its colour, the line under it.
    run_wait: (String, [u8; 3], String),
    /// Pipelines (the panel calls them shaders) not made yet, and their share of the
    /// most that waited since none did.
    shaders: (u64, f32),
    frame_ms: f64,
    gpu_ms: f64,
    gpu_pct: u32,
    submit_ms: f64,
    low1_fps: f64,
    max_ms: f64,
    draws: u64,
    dropped: u64,
    prep_ms: f64,
    back_ms: f64,
    waits: f64,
    wait_ms: f64,
    merged_pages: f64,
    width: u32,
    height: u32,
    gpu_name: String,
    vram_used_gb: f64,
    vram_budget_gb: f64,
    vram_shared_gb: f64,
    vram_rt_gb: f64,
    vram_tex_gb: f64,
    vram_buf_gb: f64,
    vram_bvh_gb: f64,
    vram_oth_gb: f64,
    cpu_name: String,
    cpu_pct: f32,
    cores_pct: Vec<f32>,
    proc_ram_gb: f64,
    sys_ram_used_gb: f64,
    sys_ram_total_gb: f64,
    sys_commit_gb: f64,
    history_ms: Vec<f32>,
}

fn fps_color(fps: f64) -> [u8; 3] {
    if fps >= 25.0 {
        GREEN
    } else if fps >= 14.0 {
        YELLOW
    } else {
        ORANGE
    }
}

fn trunc(s: &str, max: usize) -> String {
    if s.len() <= max { s.to_owned() } else { s[..max].to_owned() }
}

/// When the bench started this run (`VICTORY_RUN_STARTED`, Unix ms), if it did.
fn run_started() -> Option<u64> {
    static AT: OnceLock<Option<u64>> = OnceLock::new();
    *AT.get_or_init(|| std::env::var("VICTORY_RUN_STARTED").ok()?.trim().parse().ok())
}

/// The run's limit in seconds (`VICTORY_RUN_SECONDS`), if it has one.
fn run_seconds() -> Option<u64> {
    static LIMIT: OnceLock<Option<u64>> = OnceLock::new();
    *LIMIT.get_or_init(|| std::env::var("VICTORY_RUN_SECONDS").ok()?.trim().parse().ok().filter(|&s: &u64| s > 0))
}

/// The panel's numbers in files (`VICTORY_PANEL_LOG=<folder>`; the bench sets
/// it to the run's folder): `panel.csv`, a row a text of the panel (four a
/// second) with all it shows, and `frames.csv`, every frame's time. Only while
/// the panel is shown (hidden, it measures nothing).
struct Log {
    panel: std::io::BufWriter<std::fs::File>,
    frames: std::io::BufWriter<std::fs::File>,
    began: Instant,
    /// The cores in `panel.csv`'s header (0: not written yet).
    cores: usize,
}

/// The files, if asked for and made.
fn log() -> Option<std::sync::MutexGuard<'static, Log>> {
    static LOG: OnceLock<Option<std::sync::Mutex<Log>>> = OnceLock::new();
    LOG.get_or_init(|| {
        let folder = std::path::PathBuf::from(std::env::var_os("VICTORY_PANEL_LOG")?);
        std::fs::create_dir_all(&folder).ok()?;
        let file = |name: &str| std::fs::File::create(folder.join(name)).ok().map(std::io::BufWriter::new);
        let mut frames = file("frames.csv")?;
        let _ = writeln!(frames, "t_s,frame_ms");
        Some(std::sync::Mutex::new(Log { panel: file("panel.csv")?, frames, began: Instant::now(), cores: 0 }))
    })
    .as_ref()
    .map(|log| log.lock().unwrap_or_else(|e| e.into_inner()))
}

impl Log {
    /// A frame was presented `ms` after the one before.
    fn frame(&mut self, ms: f64) {
        let _ = writeln!(self.frames, "{:.3},{ms:.2}", self.began.elapsed().as_secs_f64());
    }

    /// The panel's numbers were made again. Both files are then written out:
    /// the game is ended from outside, not closed.
    fn row(&mut self, s: &Snapshot) {
        if self.cores == 0 {
            self.cores = s.cores_pct.len().max(1);
            let mut head = String::from(
                "unix_ms,t_s,fps,frame_ms,in_world,run_min_fps,run_avg_fps,run_max_fps,gpu_pct,gpu_ms,submit_ms,\
                 low1_fps,worst_ms,draws,dropped,prep_ms,back_ms,waits,wait_ms,merged_pages,width,height,\
                 vram_used_gb,vram_budget_gb,vram_shared_gb,vram_rt_gb,vram_tex_gb,vram_buf_gb,vram_bvh_gb,\
                 vram_other_gb,cpu_pct,victory_ram_gb,ram_used_gb,ram_total_gb,commit_gb,shaders_left",
            );
            for core in 0..self.cores {
                head += &format!(",core{core}_pct");
            }
            let _ = writeln!(self.panel, "{head}");
        }
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let run = s.run_fps.map_or(String::from(",,"), |[low, mean, high]| format!("{low:.1},{mean:.1},{high:.1}"));
        let mut row = format!(
            "{unix},{:.3},{:.2},{:.2},{},{run},{},{:.2},{:.2},{:.1},{:.1},{},{},{:.2},{:.2},{:.2},{:.2},{:.0},{},{},\
             {:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.1},{:.2},{:.2},{:.2},{:.2},{}",
            self.began.elapsed().as_secs_f64(),
            s.fps,
            s.frame_ms,
            u8::from(s.draws as f64 >= world_draws()),
            s.gpu_pct,
            s.gpu_ms,
            s.submit_ms,
            s.low1_fps,
            s.max_ms,
            s.draws,
            s.dropped,
            s.prep_ms,
            s.back_ms,
            s.waits,
            s.wait_ms,
            s.merged_pages,
            s.width,
            s.height,
            s.vram_used_gb,
            s.vram_budget_gb,
            s.vram_shared_gb,
            s.vram_rt_gb,
            s.vram_tex_gb,
            s.vram_buf_gb,
            s.vram_bvh_gb,
            s.vram_oth_gb,
            s.cpu_pct,
            s.proc_ram_gb,
            s.sys_ram_used_gb,
            s.sys_ram_total_gb,
            s.sys_commit_gb,
            s.shaders.0,
        );
        for core in 0..self.cores {
            row += &format!(",{:.0}", s.cores_pct.get(core).copied().unwrap_or(0.0));
        }
        let _ = writeln!(self.panel, "{row}");
        let _ = self.panel.flush();
        let _ = self.frames.flush();
    }
}

/// Paints the full colour HUD canvas after the user's picture of it: six
/// sections side by side (the card, the CPU, the run's mean, the frame in the
/// middle, the picture, the pipeline's numbers), and under them a strip with
/// the frame-time line, the run's clock under the frame, the cores and how
/// far the run is.
fn paint_hud(s: &Snapshot) -> Canvas {
    use Size::{Big, Clock, Head, Mid, Small};
    let mut c = Canvas::new(BASE_W, BASE_H, BG);
    c.border(0, 0, BASE_W, BASE_H, BORDER);

    // The sections' left edges and the last one's end (the frame's section
    // lies about the box's middle); the rows of their names, their large
    // numbers and their lines.
    const EDGES: [u32; 7] = [12, 362, 652, 907, 1241, 1640, 2136];
    const NAME: u32 = 5;
    const LARGE: u32 = 30;
    const LINES: [u32; 3] = [29, 48, 67];
    let span = |i: usize| (EDGES[i], EDGES[i + 1] - EDGES[i]);
    // How many characters of a size a section holds.
    let fits = |i: usize, size: Size| ((EDGES[i + 1] - EDGES[i] - 12) / size.wide()) as usize;
    for &x in &EDGES[1..6] {
        c.rect(x, 12, 1, 76, BORDER);
    }
    c.rect(12, 92, BASE_W - 24, 1, BORDER);
    // (A line of the small size beside a large number stands on its line.)
    let beside = LARGE + (Mid.high() - Small.high()) * 3 / 4;

    // 1. The card: how busy, its time a frame, and its memory.
    let (x, w) = span(0);
    let card = s.gpu_name.replace("AMD ", "").replace("Radeon ", "").replace("NVIDIA ", "").replace("GeForce ", "");
    c.centred((x, w), NAME, Head, &[(&trunc(&format!("GPU / {card}"), fits(0, Head)), LABEL)]);
    // (The row's parts follow each other at one gap, as far in from both of
    // the section's sides: room kept for "100%" left a hole behind "71%".)
    let end = c.text(x + 18, LARGE, Mid, WHITE, &format!("{}%", s.gpu_pct));
    let end = c.text(end + 14, beside, Small, WHITE, &trunc(&format!("{:.1} ms", s.gpu_ms), 8));
    c.meter(end + 14, beside + 5, (x + w - 18).saturating_sub(end + 14), 12, s.gpu_pct as f32 / 100.0, BAR_FILL_LO);
    let vram_col = if s.vram_budget_gb > 0.0 && s.vram_used_gb / s.vram_budget_gb >= 0.92 {
        ORANGE
    } else {
        WHITE
    };
    let vram = format!("VRAM {:.1} / {:.1} GB * SHR {:.1} GB", s.vram_used_gb, s.vram_budget_gb, s.vram_shared_gb);
    c.centred((x, w), LINES[2], Small, &[(&trunc(&vram, fits(0, Small)), vram_col)]);

    // 2. The CPU: how busy, and the machine's memory.
    let (x, w) = span(1);
    let cpu = format!("CPU / {}", s.cpu_name.replace("Core ", ""));
    c.centred((x, w), NAME, Head, &[(&trunc(&cpu, fits(1, Head)), PURPLE)]);
    let end = c.text(x + 18, LARGE, Mid, WHITE, &format!("{:.0}%", s.cpu_pct));
    c.meter(end + 14, beside + 5, (x + w - 18).saturating_sub(end + 14), 12, s.cpu_pct / 100.0, PURPLE);
    let ram = format!("RAM {:.1} / {:.1} GB", s.sys_ram_used_gb, s.sys_ram_total_gb);
    c.centred((x, w), LINES[2], Small, &[(&trunc(&ram, fits(1, Small)), WHITE)]);

    // 3. The run's mean frame rate in the world, its lowest and highest.
    c.centred(span(2), NAME, Head, &[("AVERAGE FPS", LABEL)]);
    match s.run_fps {
        Some([low, mean, high]) => {
            c.centred(span(2), LARGE, Mid, &[(&format!("{mean:.1}"), fps_color(mean))]);
            let ends = format!("MIN {low:.1} * MAX {high:.1}");
            c.centred(span(2), LINES[2], Small, &[(&trunc(&ends, fits(2, Small)), WHITE)]);
        }
        None => {
            let (large, color, line) = &s.run_wait;
            c.centred(span(2), LARGE, Mid, &[(large.as_str(), *color)]);
            c.centred(span(2), LINES[2], Small, &[(&trunc(line, fits(2, Small)), MUTED)]);
        }
    }

    // 4. The frame, in the middle: its time, and the frame rate large.
    c.centred(span(3), NAME - 1, Head, &[("FRAME ", MUTED), (&format!("{:.1} ms", s.frame_ms), WHITE)]);
    let fps_str = format!("{:.1}", s.fps);
    let wide = fps_str.len() as u32 * Big.wide() + Mid.wide() / 2 + 3 * Mid.wide();
    let at = span(3).0 + span(3).1.saturating_sub(wide) / 2;
    let end = c.text(at, 31, Big, fps_color(s.fps), &fps_str);
    c.text(end + Mid.wide() / 2, 31 + (Big.high() - Mid.high()) * 3 / 4, Mid, fps_color(s.fps), "FPS");

    // 5. The picture: its size, the draws, the card's memory by kind (render
    //    targets, textures, card buffers, ray structures, other), and ours.
    c.centred(span(4), NAME, Head, &[(&format!("RENDER / {} ^ {}", s.width, s.height), LABEL)]);
    let draws = format!("DRAWS {} * RT {:.1}", s.draws, s.vram_rt_gb);
    c.centred(span(4), LINES[0], Small, &[(&trunc(&draws, fits(4, Small)), WHITE)]);
    let kinds = format!(
        "TX {:.1} * BF {:.1} * BV {:.1} * O {:.1}",
        s.vram_tex_gb, s.vram_buf_gb, s.vram_bvh_gb, s.vram_oth_gb
    );
    c.centred(span(4), LINES[1], Small, &[(&trunc(&kinds, fits(4, Small)), WHITE)]);
    c.centred(span(4), LINES[2], Small, &[(&format!("VICTORY RAM {:.1} GB", s.proc_ram_gb), WHITE)]);

    // 6. CPU preparing, copy-back (as DexNom's box) and submitting, the waits
    //    for the card and the pages put in under its work (those of the
    //    whole-world bursts), the draws dropped, the memory committed, and
    //    the frame's 1% low and longest.
    c.centred(span(5), NAME, Head, &[("PIPELINE DIAGNOSTICS", LABEL)]);
    let prep = format!("PREP {:.1} * BACK {:.1} * SUB {:.1} ms", s.prep_ms, s.back_ms, s.submit_ms);
    c.centred(span(5), LINES[0], Small, &[(&trunc(&prep, fits(5, Small)), WHITE)]);
    let waits = format!("WAITS {:.2} / {:.1} ms * MERGE {:.0}", s.waits, s.wait_ms, s.merged_pages);
    c.centred(span(5), LINES[1], Small, &[(&trunc(&waits, fits(5, Small)), WHITE)]);
    let dropped = s.dropped.to_string();
    let rest = format!(" * CMT {:.1} * 1% {:.0} * WORST {:.0} ms", s.sys_commit_gb, s.low1_fps, s.max_ms);
    let drop_col = if s.dropped > 0 { ORANGE } else { WHITE };
    c.centred(span(5), LINES[2], Small, &[("DROP ", WHITE), (&dropped, drop_col), (&rest, WHITE)]);

    // The strip under them.
    // (41 rows since the graph was too small to read in game; the rest keeps its 27, in the middle.)
    let (by, bh) = (97u32, 41u32);
    let (oy, oh) = (by + 7, 27u32);

    // The frame rate as a heart monitor draws a pulse, the newest at the
    // right: a light blue line (two rows) in the middle is the usual pace just before a frame; a
    // frame faster than that is a green spike up, a slower one a red spike
    // down. Within 5% of that pace a frame stays on the line (every frame
    // drawn was grass too noisy to read); 35% off it is the full height.
    // (Centred under the first three sections, well in from their sides.)
    let (gx, gw) = (EDGES[0] + 60, EDGES[3] - EDGES[0] - 120);
    let (mid_y, half) = (by + bh / 2, (bh / 2 - 1) as f32);
    // The graph is the last 5 seconds (the user's wish: larger spikes), a
    // frame as wide as it was long: 5 px at 30 FPS.
    const SPAN_MS: f32 = 5000.0;
    // (A frame is held against the middle one of the 20 before it, not the
    // mean of all shown: after a menu at twice the world's rate that mean lay
    // between the two, and the menu was all green, the world all red. A
    // change of pace is now a burst and then the line again; the middle one,
    // so that one long frame does not move the line for those behind it.)
    let mut before = [0f32; 20];
    let mut right = (gx + gw) as f32;
    for (i, &ms) in s.history_ms.iter().enumerate().rev() {
        if right <= gx as f32 {
            break;
        }
        let left = (right - ms * gw as f32 / SPAN_MS).max(gx as f32);
        let (x, wide) = (left.round() as u32, ((right.round() - left.round()) as u32).max(1));
        right = left;
        let from = i.saturating_sub(before.len());
        let past = &mut before[..i - from];
        past.copy_from_slice(&s.history_ms[from..i]);
        past.sort_by(f32::total_cmp);
        let usual = 1e3 / past.get(past.len() / 2).copied().unwrap_or(ms).max(0.001);
        let off = (1e3 / ms.max(0.001) - usual) / usual.max(0.001);
        let len = (((off.abs() - 0.05) / 0.30).clamp(0.0, 1.0) * half).round() as u32;
        if len == 0 {
            continue;
        }
        if off > 0.0 {
            c.rect(x, mid_y - len, wide, len, GREEN);
        } else {
            c.rect(x, mid_y + 2, wide, len, RED);
        }
    }
    c.rect(gx, mid_y, gw, 2, LABEL);

    // The test run's clock under the frame's section (the bench's
    // `VICTORY_RUN_STARTED`, Unix ms, and `VICTORY_RUN_SECONDS`, its limit),
    // and under the pipeline's how far a run with a limit is.
    if let Some(started) = run_started() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let t = now.saturating_sub(started) / 1000;
        let clock = |s: u64| format!("{:02}:{:02}", s / 60, s % 60);
        let line = match run_seconds() {
            Some(limit) => format!("RUN {} / {}", clock(t), clock(limit)),
            None => format!("RUN {}", clock(t)),
        };
        c.rect(EDGES[3], oy + 3, 2, oh - 6, ORANGE);
        c.rect(EDGES[4] - 1, oy + 3, 2, oh - 6, ORANGE);
        c.centred(span(3), oy + 1, Clock, &[(&trunc(&line, fits(3, Clock)), ORANGE)]);
    }

    // Under the pipeline's section, in words anyone reads: SHADERS, a bar of
    // what is still to compile (full at the most that waited, empty when
    // nothing does: it stays there empty), and "212 left" or READY. A cold
    // cache queues hundreds; the frame rate counts only once this says READY.
    // The bar is centred under the section, the texts at its two ends.
    let (left, share) = s.shaders;
    let (x, w) = span(5);
    let (bar_w, bar_h) = (230u32, 10u32);
    let (bar_x, bar_y) = (x + (w - bar_w) / 2, oy + 9);
    c.text(bar_x - 14 - 7 * Small.wide(), oy + 4, Small, LABEL, "SHADERS");
    c.rect(bar_x, bar_y, bar_w, bar_h, BORDER);
    c.rect(bar_x + 1, bar_y + 1, bar_w - 2, bar_h - 2, BAR_BG);
    if left > 0 {
        let fill = ((share.clamp(0.0, 1.0) * (bar_w - 2) as f32).round() as u32).max(3);
        c.rect(bar_x + 1, bar_y + 1, fill, bar_h - 2, ORANGE);
        c.text(bar_x + bar_w + 14, oy + 4, Small, ORANGE, &trunc(&format!("{left} left"), 10));
    } else {
        c.text(bar_x + bar_w + 14, oy + 4, Small, GREEN, "READY");
    }
    // (Its ends round.)
    for (cx, cy) in [(bar_x, bar_y), (bar_x + bar_w - 1, bar_y), (bar_x, bar_y + bar_h - 1), (bar_x + bar_w - 1, bar_y + bar_h - 1)] {
        c.rect(cx, cy, 1, 1, BG);
    }

    // Per-core CPU bars under the picture's section.
    // One a logical processor (up to 32), the row centred under the section.
    let (x, w) = span(4);
    let cores = s.cores_pct.len().clamp(1, 32);
    let gap = 3u32;
    let cw = ((w - 48 + gap) / cores as u32).saturating_sub(gap).max(3);
    let cx = x + w.saturating_sub(cores as u32 * (cw + gap) - gap) / 2;
    let (bar_y, bar_h) = (oy + 4, oh - 8);
    for (i, &pct) in s.cores_pct.iter().take(cores).enumerate() {
        let bx = cx + i as u32 * (cw + gap);
        c.rect(bx, bar_y, cw, bar_h, BAR_BG);
        let fh = (((pct / 100.0) * bar_h as f32).round() as u32).min(bar_h);
        if fh > 0 {
            let col = if pct >= 85.0 { BAR_FILL_HI } else { BAR_FILL_LO };
            c.rect(bx, bar_y + bar_h - fh, cw, fh, col);
        }
    }

    c.round();
    c
}

/// The buffers of a box that size and format.
struct Buffers {
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    card: ID3D12Resource,
    /// The upload written last.
    turn: usize,
    /// It is not in the card's buffer yet.
    fresh: bool,
    /// `card` has already been copied into once and now sits in `COPY_SOURCE`.
    uploaded: bool,
}

// SAFETY: free-threaded resources, and memory only written under the presenter's lock.
unsafe impl Send for Buffers {}

impl Buffers {
    fn new(host: &Host, format: DXGI_FORMAT, scale: u32) -> Option<Buffers> {
        let (width, height) = size(scale);
        let pitch = (width * bpp(format)? as u32).next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(height);
        let uploads = (0..UPLOADS).map(|_| host.upload_buffer(bytes)).collect::<Option<Vec<_>>>()?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut card: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut card)
                .ok()?;
        }
        Some(Buffers { format, scale, pitch, uploads, card: card?, turn: 0, fresh: false, uploaded: false })
    }

    fn write(&mut self, snap: &Snapshot) {
        let picture = paint_hud(snap).pack(self.scale, self.format, self.pitch as usize);
        self.turn = (self.turn + 1) % UPLOADS;
        // SAFETY: a mapped upload buffer of the picture's size, which the card read a second or more ago.
        unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), self.uploads[self.turn].1, picture.len()) };
        self.fresh = true;
    }
}

/// The panel of a presenter.
pub(super) struct Panel {
    since: Instant,
    frames: u32,
    last: Instant,
    worst: f64,
    /// The run so far: frames, their time, the lowest and highest frame rate of a text's
    /// span. From nothing again when the box is shown again (F1 twice).
    run: (u64, Duration, f64, f64),
    hidden: bool,
    /// When the panel was made: about the game's start.
    began: Instant,
    /// The most pipelines that waited to be made since none did.
    most_waiting: u64,
    /// What this took since the last text.
    cost: Duration,
    before: Counters,
    history: VecDeque<f32>,
    cpu: CpuMeter,
    last_size: (u32, u32),
    snap: Option<Snapshot>,
    changed: bool,
    buffers: Option<Buffers>,
    failed: bool,
}

impl Panel {
    pub(super) fn new() -> Panel {
        let now = Instant::now();
        Panel {
            since: now,
            frames: 0,
            last: now,
            worst: 0.0,
            run: (0, Duration::ZERO, f64::MAX, 0.0),
            hidden: false,
            began: now,
            most_waiting: 0,
            cost: Duration::ZERO,
            before: Counters::default(),
            history: VecDeque::with_capacity(HISTORY),
            cpu: CpuMeter::default(),
            last_size: (0, 0),
            snap: None,
            changed: false,
            buffers: None,
            failed: false,
        }
    }

    /// A frame was presented; `line`: the counters go back to 0 right behind
    /// this call. (Not shown it asks for the key's state and no more.)
    pub(super) fn frame(&mut self, line: bool) {
        if pressed(&HIDE) {
            shown().fetch_xor(true, Ordering::Relaxed);
        }
        // Del: the run's rates start again (as after hiding and showing).
        if pressed(&AGAIN) {
            self.hidden = true;
        }
        if !shown().load(Ordering::Relaxed) {
            self.frames = 0;
            self.hidden = true;
            return;
        }
        if std::mem::take(&mut self.hidden) {
            self.run = (0, Duration::ZERO, f64::MAX, 0.0);
        }
        let now = Instant::now();
        let dt_ms = (now - self.last).as_secs_f64() * 1e3;
        if self.frames == 0 && now - self.last > 2 * EVERY {
            (self.since, self.last, self.worst, self.before) = (now, now, 0.0, Counters::now());
            self.frames = 0;
            self.cpu.sample();
        } else {
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(dt_ms as f32);
            if let Some(mut log) = log() {
                log.frame(dt_ms);
            }
            self.worst = self.worst.max(dt_ms);
            self.last = now;
        }
        self.frames += 1;
        let elapsed = now - self.since;
        if elapsed < EVERY && !(line && elapsed * 2 >= EVERY) {
            return;
        }
        let Some(host) = super::host() else { return };
        self.cpu.sample();
        let frames = f64::from(self.frames);
        let counters = Counters::now();
        let c = counters.since(self.before, frames);
        self.before = counters;

        let ms = elapsed.as_secs_f64() * 1e3 / frames;
        let fps = 1e3 / ms.max(0.001);
        // (Those queued, or at least those being compiled now.)
        let waiting = crate::pipeline::making().max(crate::pipeline::busy().0 as u64);
        self.most_waiting = if waiting == 0 { 0 } else { self.most_waiting.max(waiting) };
        // Only what was drawn in the world counts for the run's rates: menus,
        // loading screens and films run few draws and far faster (or far
        // slower) than the world, and a mean takes long to come back from them.
        // Nor does a span count while shaders are compiled (the user, 2026-11-29:
        // run B of 22:34 was at 8 to 15 FPS for 100 s of them), nor the game's
        // first minute, in which it loads (`VICTORY_PANEL_SETTLE_S`, 60).
        let settle = settle_s().saturating_sub(now.duration_since(self.began).as_secs());
        // What stands in the mean's place until there is one, its colour and
        // the line under it: SHADERS in orange while they compile, else the
        // first minute counting down, else that the world is not drawn.
        let run_wait = if waiting > 0 {
            ("SHADERS".to_owned(), ORANGE, format!("{waiting} left to compile"))
        } else if settle > 0 {
            (format!("{}:{:02}", settle / 60, settle % 60), LABEL, "starts after loading".to_owned())
        } else if c[10] < world_draws() {
            ("--".to_owned(), MUTED, "not in the world yet".to_owned())
        } else {
            self.run = (self.run.0 + u64::from(self.frames), self.run.1 + elapsed, self.run.2.min(fps), self.run.3.max(fps));
            (String::new(), MUTED, String::new())
        };
        let run_fps = (self.run.0 > 0).then(|| [self.run.2, self.run.0 as f64 / self.run.1.as_secs_f64().max(0.001), self.run.3]);
        let idle = (c[1] / 1e3).min(ms);
        let gpu_ms = (ms - idle).max(0.0);
        let gpu_pct = ((gpu_ms / ms.max(0.001)) * 100.0).clamp(0.0, 100.0).round() as u32;
        let submit_ms = c[0] / 1e3;

        // 1% low FPS from recent history.
        let low1_fps = if !self.history.is_empty() {
            let mut sorted: Vec<f32> = self.history.iter().copied().collect();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let idx = (sorted.len() * 99 / 100).min(sorted.len() - 1);
            1e3 / f64::from(sorted[idx]).max(0.001)
        } else {
            fps
        };

        let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        let private = process_private_bytes();
        let [budget, used, _, shared] = host.video_memory().unwrap_or_default();
        let all_tex = crate::resource::HOST_TEXTURES[1].load(Ordering::Relaxed);
        let filled_tex = crate::resource::KINDS[1].load(Ordering::Relaxed);
        let rt_bytes = all_tex.saturating_sub(filled_tex);
        let pool_bytes = crate::pool::memory()[0] << 20;
        let tex_bytes = filled_tex.max(pool_bytes) + crate::tiles::given_total();
        let [buf_bytes, bvh_bytes] = crate::shadow::vram_breakdown();
        let known = rt_bytes + tex_bytes + buf_bytes + bvh_bytes;
        let oth_bytes = used.saturating_sub(known);
        let (sys_used, sys_total, sys_commit, _) = system_memory();
        let (gpu_name, _) = gpu_info(host);

        self.snap = Some(Snapshot {
            fps,
            run_fps,
            run_wait,
            shaders: (waiting, waiting as f32 / self.most_waiting.max(1) as f32),
            frame_ms: ms,
            gpu_ms,
            gpu_pct,
            submit_ms,
            low1_fps,
            max_ms: self.worst,
            draws: c[10].round() as u64,
            dropped: c[8].round() as u64,
            prep_ms: c[11] / 1e3,
            back_ms: c[15] / 1e3,
            waits: c[12],
            wait_ms: c[13] / 1e3,
            merged_pages: c[14],
            width: self.last_size.0,
            height: self.last_size.1,
            gpu_name: gpu_name.clone(),
            vram_used_gb: gb(used),
            vram_budget_gb: gb(budget),
            vram_shared_gb: gb(shared),
            vram_rt_gb: gb(rt_bytes),
            vram_tex_gb: gb(tex_bytes),
            vram_buf_gb: gb(buf_bytes),
            vram_bvh_gb: gb(bvh_bytes),
            vram_oth_gb: gb(oth_bytes),
            cpu_name: cpu_name().to_owned(),
            cpu_pct: self.cpu.total_pct,
            cores_pct: self.cpu.cores_pct.clone(),
            proc_ram_gb: gb(private),
            sys_ram_used_gb: gb(sys_used),
            sys_ram_total_gb: gb(sys_total),
            sys_commit_gb: gb(sys_commit),
            history_ms: self.history.iter().copied().collect(),
        });
        self.changed = true;
        if let (Some(mut log), Some(snap)) = (log(), self.snap.as_ref()) {
            log.row(snap);
        }
        (self.since, self.frames, self.worst) = (now, 0, 0.0);
        self.cost = now.elapsed();
    }

    /// Records the copy of the box onto `back`, a buffer of the swap chain of
    /// that size and format in the state to be copied into.
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
    ) {
        self.last_size = (width, height);
        if !shown().load(Ordering::Relaxed) || self.failed {
            return;
        }
        let Some(snap) = self.snap.as_ref() else {
            return;
        };
        let began = Instant::now();
        // Not the title's: the frame recorder leaves it out.
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let scale = scale(height);
        if self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale)) {
            // (What the card may still read stays: a picture's size changes once or twice in a run.)
            std::mem::forget(self.buffers.take());
            self.buffers = Buffers::new(host, format, scale);
            self.failed = self.buffers.is_none();
            self.changed = true;
        }
        let Some(buffers) = &mut self.buffers else { return };
        if std::mem::take(&mut self.changed) {
            buffers.write(snap);
        }
        let (w, h) = size(scale);
        let list = &list.list;
        // SAFETY: an open list and live resources; the box lies within both.
        unsafe {
            if std::mem::take(&mut buffers.fresh) {
                if buffers.uploaded {
                    list.ResourceBarrier(&[transition(
                        &buffers.card,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
                list.CopyResource(&buffers.card, &buffers.uploads[buffers.turn].0);
                list.ResourceBarrier(&[transition(
                    &buffers.card,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                buffers.uploaded = true;
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffers.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: w,
                            Height: h,
                            Depth: 1,
                            RowPitch: buffers.pitch,
                        },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            // Row by row where the corners are round: those rows narrower.
            let below = h.min(height);
            let across = w.min(width);
            let (left, top) = (left_col(width, across), top_row(height, below));
            let cut = |row: u32| (inset(row.min(h - 1 - row) / scale) * scale).min(across / 2);
            let mut row = 0;
            while row < below {
                let mut next = row + 1;
                while next < below && cut(next) == cut(row) {
                    next += 1;
                }
                let part = D3D12_BOX {
                    left: cut(row),
                    top: row,
                    front: 0,
                    right: across - cut(row),
                    bottom: next,
                    back: 1,
                };
                list.CopyTextureRegion(&to, left + cut(row), top + row, 0, &from, Some(&part));
                row = next;
            }
        }
        self.cost += began.elapsed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every size has its letters, and they are not empty.
    #[test]
    fn letters_are_there() {
        for font in &FONTS {
            assert!(font.w > 4 && font.h > 8);
            let cell = |c: u8| &font.cells[(c - 32) as usize * font.w * font.h..][..font.w * font.h];
            assert!(cell(b' ').iter().all(|&v| v == 0));
            for c in (b'0'..=b'9').chain(b'A'..=b'Z').chain(b'a'..=b'z').chain(*b"./-|%:*^") {
                assert!(cell(c).iter().any(|&v| v > 128), "{} at {}", c as char, font.h);
            }
        }
    }

    /// The corners: round at the ends, straight past the radius.
    #[test]
    fn corners_are_round() {
        assert!(inset(0) > inset(3) && inset(3) > inset(ROUND - 1));
        assert_eq!(inset(ROUND), 0);
    }

    #[test]
    fn a_box_is_painted() {
        let snap = Snapshot {
            fps: 32.0,
            run_fps: Some([12.3, 30.4, 60.1]),
            run_wait: (String::new(), MUTED, String::new()),
            shaders: (212, 0.62),
            frame_ms: 31.2,
            gpu_ms: 28.7,
            gpu_pct: 92,
            submit_ms: 19.8,
            low1_fps: 14.0,
            max_ms: 95.0,
            draws: 8903,
            dropped: 0,
            prep_ms: 0.0,
            back_ms: 0.0,
            waits: 0.0,
            wait_ms: 0.0,
            merged_pages: 0.0,
            width: 2560,
            height: 1440,
            gpu_name: "AMD RADEON RX 9070 XT".into(),
            vram_used_gb: 11.4,
            vram_budget_gb: 13.2,
            vram_shared_gb: 4.2,
            vram_rt_gb: 2.8,
            vram_tex_gb: 3.5,
            vram_buf_gb: 1.2,
            vram_bvh_gb: 0.8,
            vram_oth_gb: 3.1,
            cpu_name: "AMD RYZEN 7 9800X3D".into(),
            cpu_pct: 34.0,
            cores_pct: vec![60.0, 40.0, 90.0, 20.0],
            proc_ram_gb: 32.4,
            sys_ram_used_gb: 41.2,
            sys_ram_total_gb: 61.4,
            sys_commit_gb: 48.0,
            history_ms: vec![28.0, 31.0, 85.0, 32.0],
        };
        // The data files: a row has as many fields as the header names.
        let folder = std::env::temp_dir().join(format!("victory-panel-log-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str| std::io::BufWriter::new(std::fs::File::create(folder.join(name)).unwrap());
        let mut log = Log { panel: file("panel.csv"), frames: file("frames.csv"), began: Instant::now(), cores: 0 };
        log.frame(33.3);
        log.row(&snap);
        let text = std::fs::read_to_string(folder.join("panel.csv")).unwrap();
        let fields: Vec<usize> = text.lines().map(|line| line.split(',').count()).collect();
        assert_eq!(fields, [36 + snap.cores_pct.len(); 2], "{text}");
        assert_eq!(std::fs::read_to_string(folder.join("frames.csv")).unwrap().lines().count(), 1);
        let _ = std::fs::remove_dir_all(&folder);
        // A look at the layout without a run: `VICTORY_PANEL_DUMP=<file.ppm>`.
        if let Ok(path) = std::env::var("VICTORY_PANEL_DUMP") {
            let full = Snapshot {
                cores_pct: (0..24).map(|i| (i * 37 % 100) as f32).collect(),
                // (As a run in the world goes, by the bench's numbers: about 33 ms
                // a frame, each some percent off, now and then a long one and a
                // short one behind it, and a stretch of heavier ones.)
                history_ms: {
                    let mut seed = 0x2545_f491u32;
                    let mut next = move || {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        (seed >> 8) as f32 / (1u32 << 24) as f32
                    };
                    let mut after_long = false;
                    (0..HISTORY)
                        .map(|i| {
                            let wobble = (next() + next() + next() - 1.5) * 0.16;
                            let heavy = if (230..300).contains(&i) { 0.5 } else if (360..390).contains(&i) { 1.25 } else { 1.0 };
                            let long = next() < 0.012;
                            let ms = 33.0 * heavy * (1.0 + wobble) * if long { 2.1 } else if after_long { 0.7 } else { 1.0 };
                            after_long = long;
                            ms
                        })
                        .collect()
                },
                // (`VICTORY_PANEL_DUMP_WAIT=shaders|count|world`: before there is a mean.)
                run_fps: if std::env::var_os("VICTORY_PANEL_DUMP_WAIT").is_some() { None } else { snap.run_fps },
                run_wait: match std::env::var("VICTORY_PANEL_DUMP_WAIT").ok().as_deref() {
                    Some("shaders") => ("SHADERS".into(), ORANGE, "212 left to compile".into()),
                    Some("count") => ("0:42".into(), LABEL, "starts after loading".into()),
                    Some(_) => ("--".into(), MUTED, "not in the world yet".into()),
                    None => snap.run_wait.clone(),
                },
                // (`VICTORY_PANEL_DUMP_READY`: with nothing left to compile.)
                shaders: if std::env::var_os("VICTORY_PANEL_DUMP_READY").is_some() { (0, 0.0) } else { snap.shaders },
                gpu_name: snap.gpu_name.clone(),
                cpu_name: snap.cpu_name.clone(),
                ..snap
            };
            let canvas = paint_hud(&full);
            let mut out = format!("P6\n{} {}\n255\n", canvas.w, canvas.h).into_bytes();
            out.extend(canvas.rgb.iter().flatten());
            std::fs::write(path, out).unwrap();
            return;
        }
        let canvas = paint_hud(&snap);
        for scale in [1u32, 2] {
            let (width, height) = size(scale);
            let pitch = (width * 4).next_multiple_of(256) as usize;
            let packed = canvas.pack(scale, DXGI_FORMAT_R10G10B10A2_UNORM, pitch);
            assert_eq!(packed.len(), pitch * height as usize);
            let mut border = [0u8; 4];
            encode(DXGI_FORMAT_R10G10B10A2_UNORM, BORDER, &mut border);
            assert_eq!(&packed[0..4], &border);
        }
    }

    #[test]
    fn counters_that_went_back_to_nothing_count_from_there() {
        let (mut a, mut b) = (Counters::default(), Counters::default());
        (a.0[0], b.0[0]) = (10, 30);
        (a.0[1], b.0[1]) = (50, 20);
        let c = b.since(a, 10.0);
        assert_eq!((c[0], c[1]), (2.0, 2.0));
    }
}
