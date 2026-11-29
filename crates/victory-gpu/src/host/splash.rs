//! A picture of ours instead of the title's while the start lasts
//! (`VICTORY_SPLASH=<file.bmp>` with `VICTORY_AUTO_START=1`, `crate::start`):
//! the title's first screen is an empty one that waits for a button we press
//! for it, so there is nothing on it to read.
//!
//! The file is an uncompressed 24 or 32 bit BMP of any size
//! (`Patches\Make-Splash.ps1` makes one from any image). It is fitted to the
//! swap chain's picture once (it fills it; what sticks out at two sides is cut
//! off), written in the swap chain's format into an upload buffer, and each
//! present copies that over the whole back buffer, as the panel's box is.
//! The buffer is let go a second or two after the start is over.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::panel::{bpp, encode};
use super::{Host, HostList};

/// Presents after the start for which the buffer is kept: the card may still
/// read it for the last ones sent.
const KEPT: u32 = 120;

/// A decoded picture, rows from the top, red first.
struct Picture {
    width: usize,
    height: usize,
    rgb: Vec<[u8; 3]>,
}

impl Picture {
    /// An uncompressed 24 or 32 bit BMP.
    fn bmp(file: &[u8]) -> Option<Picture> {
        let u32_at = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?));
        let u16_at = |at: usize| Some(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?));
        if file.get(..2)? != b"BM" || u32_at(14)? < 40 {
            return None;
        }
        let pixels = u32_at(10)? as usize;
        let (width, rows) = (u32_at(18)? as i32, u32_at(22)? as i32);
        let (bits, packing) = (u16_at(28)?, u32_at(30)?);
        // 0: plain rows; 3 with 32 bits: the same with the usual masks.
        let plain = packing == 0 || (packing == 3 && bits == 32);
        if width <= 0 || rows == 0 || !plain || !(bits == 24 || bits == 32) {
            return None;
        }
        let (width, height) = (width as usize, rows.unsigned_abs() as usize);
        if width > 16384 || height > 16384 {
            return None;
        }
        let step = usize::from(bits / 8);
        let pitch = (width * step).next_multiple_of(4);
        let data = file.get(pixels..pixels.checked_add(pitch.checked_mul(height)?)?)?;
        let mut rgb = Vec::with_capacity(width * height);
        for y in 0..height {
            // Rows come bottom first unless the height is negative.
            let row = if rows > 0 { height - 1 - y } else { y };
            let row = &data[row * pitch..row * pitch + width * step];
            rgb.extend(row.chunks_exact(step).map(|p| [p[2], p[1], p[0]]));
        }
        Some(Picture { width, height, rgb })
    }

    /// The colour at `(x, y)` of a `width` x `height` picture this one fills.
    fn at(&self, x: usize, y: usize, (width, height): (usize, usize)) -> [u8; 3] {
        let (w, h) = (self.width as f32, self.height as f32);
        let scale = (w / width as f32).min(h / height as f32);
        let across = (x as f32 + 0.5 - width as f32 / 2.0) * scale + w / 2.0 - 0.5;
        let down = (y as f32 + 0.5 - height as f32 / 2.0) * scale + h / 2.0 - 0.5;
        let (across, down) = (across.clamp(0.0, w - 1.0), down.clamp(0.0, h - 1.0));
        let (x0, y0) = (across as usize, down as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (across - x0 as f32, down - y0 as f32);
        let get = |x: usize, y: usize| self.rgb[y * self.width + x];
        let (a, b, c, d) = (get(x0, y0), get(x1, y0), get(x0, y1), get(x1, y1));
        std::array::from_fn(|i| {
            let top = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * fx;
            let bottom = f32::from(c[i]) + (f32::from(d[i]) - f32::from(c[i])) * fx;
            (top + (bottom - top) * fy).round() as u8
        })
    }

    /// The picture as a swap chain's of that size and format, rows `pitch` apart.
    fn pack(&self, (width, height): (usize, usize), format: DXGI_FORMAT, pitch: usize) -> Vec<u8> {
        let bytes = bpp(format).unwrap_or(4);
        let mut out = vec![0u8; pitch * height];
        for (y, row) in out.chunks_exact_mut(pitch).enumerate() {
            for (x, dst) in row.chunks_exact_mut(bytes).take(width).enumerate() {
                encode(format, self.at(x, y, (width, height)), dst);
            }
        }
        out
    }
}

/// The asked picture, read once. `None`: not asked, or not usable (said once).
fn picture() -> Option<Picture> {
    let path = std::env::var_os("VICTORY_SPLASH").filter(|p| !p.is_empty())?;
    let picture = std::fs::read(&path).ok().as_deref().and_then(Picture::bmp);
    if picture.is_none() {
        tracing::warn!(?path, "VICTORY_SPLASH: not an uncompressed 24 or 32 bit BMP that can be read; no picture");
    }
    picture
}

struct Buffer {
    format: DXGI_FORMAT,
    size: (u32, u32),
    pitch: u32,
    upload: ID3D12Resource,
}


/// The title's picture sampled at `GRID` x `GRID` places each present, to
/// tell the first screen by ([`crate::start::flat_purple`]). The copies go
/// into one of `RING` read-back buffers in turn; the one read is the oldest,
/// which the card filled `RING - 1` presents ago.
const GRID: u32 = 12;
const RING: usize = 4;
/// Bytes between two samples in a buffer (a placed copy's alignment).
const SLOT: u64 = 512;

struct Sampler {
    format: DXGI_FORMAT,
    buffers: Vec<ID3D12Resource>,
    /// Presents sampled.
    turn: usize,
}

/// A sample's colour (red, green, blue), `None` for a format not read.
fn colour(format: DXGI_FORMAT, p: &[u8]) -> Option<[u8; 3]> {
    Some(match format.0 {
        // R8G8B8A8 and B8G8R8A8/X8, their typeless and sRGB kinds.
        27..=29 => [p[0], p[1], p[2]],
        87 | 88 | 90..=93 => [p[2], p[1], p[0]],
        // R10G10B10A2.
        23..=25 => {
            let word = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            [0, 10, 20].map(|shift| ((word >> shift & 0x3FF) >> 2) as u8)
        }
        // R16G16B16A16 float (10), unorm (11).
        10 => [0, 2, 4].map(|at| (half(u16::from_le_bytes([p[at], p[at + 1]])).clamp(0.0, 1.0) * 255.0) as u8),
        11 => [p[1], p[3], p[5]],
        _ => return None,
    })
}

/// A 16 bit float's value.
fn half(bits: u16) -> f32 {
    let (sign, exponent, fraction) = (bits >> 15, i32::from(bits >> 10 & 0x1F), f32::from(bits & 0x3FF));
    let value = match exponent {
        0 => fraction / 1024.0 * 2f32.powi(-14),
        31 => f32::INFINITY,
        e => (1.0 + fraction / 1024.0) * 2f32.powi(e - 15),
    };
    if sign == 1 { -value } else { value }
}

impl Sampler {
    fn new(host: &Host, format: DXGI_FORMAT) -> Option<Sampler> {
        colour(format, &[0; 8])?;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: SLOT * u64::from(GRID * GRID),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let buffer = || {
            let mut buffer: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a buffer.
            unsafe {
                host.device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
                    .ok()?;
            }
            buffer
        };
        Some(Sampler { format, buffers: (0..RING).map(|_| buffer()).collect::<Option<_>>()?, turn: 0 })
    }

    /// Records the copies of this present's samples out of `texture` (in the
    /// state to be copied from), and says whether the picture of `RING - 1`
    /// presents ago was the first screen's; `None` before there is one.
    fn sample(&mut self, list: &HostList, texture: &ID3D12Resource, (width, height): (u32, u32)) -> Option<bool> {
        let into = &self.buffers[self.turn % RING];
        // SAFETY: an open list and live resources; each pixel lies within the texture.
        unsafe {
            for i in 0..GRID * GRID {
                let (x, y) = ((2 * (i % GRID) + 1) * width / (2 * GRID), (2 * (i / GRID) + 1) * height / (2 * GRID));
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(into),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: SLOT * u64::from(i),
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: self.format,
                                Width: 1,
                                Height: 1,
                                Depth: 1,
                                RowPitch: 256,
                            },
                        },
                    },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let pixel = D3D12_BOX { left: x, top: y, front: 0, right: x + 1, bottom: y + 1, back: 1 };
                list.list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&pixel));
            }
        }
        self.turn += 1;
        if self.turn < RING {
            return None;
        }
        // The oldest: the one the next present writes.
        let oldest = &self.buffers[self.turn % RING];
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer of that size; the card wrote it presents ago (if it is
        // late, what is read is an older picture's or a mix: colours all the same).
        unsafe {
            oldest.Map(0, None, Some(&mut data)).ok()?;
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), (SLOT * u64::from(GRID * GRID)) as usize);
            let samples: Option<Vec<[u8; 3]>> = bytes.chunks(SLOT as usize).map(|p| colour(self.format, p)).collect();
            oldest.Unmap(0, None);
            let samples = samples?;
            if crate::start::trace() && self.turn % 30 == 0 {
                let (share, mean) = crate::start::judged(&samples);
                println!(
                    "auto start trace: present {}, format {}, {share}% alike, their colour {mean:?}, corners and middle {:?} {:?} {:?}",
                    self.turn,
                    self.format.0,
                    samples[0],
                    samples[samples.len() / 2 + GRID as usize / 2],
                    samples[samples.len() - 1],
                );
            }
            Some(crate::start::flat_purple(&samples))
        }
    }
}


/// The title's first screen cut out over our picture: its prompts ("ACCOUNT
/// PICKER (Y) / PLAYER (A)") stay to be seen, its flat background
/// ([`crate::start::SCREEN`]) is ours. The screen does not move, so one
/// picture of it is copied out (`Grab`), and `DUE` presents later every part
/// of it that is not the background's colour is laid over our picture.
const DUE: usize = 4;
/// Presents the screen is on before it is copied out (it may fade in).
const SETTLED: usize = 12;

struct Grab {
    buffer: ID3D12Resource,
    pitch: u32,
    /// Blue comes first in the title's format.
    blue_first: bool,
    /// The present from which it can be read.
    due: usize,
}

impl Grab {
    /// Records the copy of all of `texture` (4 bytes a pixel of 8 bits a
    /// part, in the state to be copied from) into a read-back buffer.
    fn new(
        host: &Host,
        list: &HostList,
        texture: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        now: usize,
    ) -> Option<Grab> {
        let blue_first = match format.0 {
            27..=29 => false,
            87 | 88 | 90..=93 => true,
            _ => return None,
        };
        let pitch = (width * 4).next_multiple_of(256);
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(pitch) * u64::from(height),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain creation; an open list and live resources; the footprint is the texture's.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
                .ok()?;
            let buffer = buffer?;
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: width, Height: height, Depth: 1, RowPitch: pitch },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            Some(Grab { buffer, pitch, blue_first, due: now + DUE })
        }
    }

    /// Our picture with the screen's prompts over it, as a swap chain's of
    /// that size and format, rows `pitch` apart.
    fn keyed(&self, picture: &Picture, (width, height): (usize, usize), format: DXGI_FORMAT, pitch: usize) -> Option<Vec<u8>> {
        let bytes = bpp(format)?;
        let mut out = vec![0u8; pitch * height];
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer of that size, written presents ago.
        unsafe {
            self.buffer.Map(0, None, Some(&mut data)).ok()?;
            let title = std::slice::from_raw_parts(data.cast::<u8>(), self.pitch as usize * height);
            for (y, row) in out.chunks_exact_mut(pitch).enumerate() {
                let from = &title[y * self.pitch as usize..];
                for (x, dst) in row.chunks_exact_mut(bytes).take(width).enumerate() {
                    let p = &from[x * 4..x * 4 + 3];
                    let is = if self.blue_first { [p[2], p[1], p[0]] } else { [p[0], p[1], p[2]] };
                    encode(format, over(picture.at(x, y, (width, height)), is), dst);
                }
            }
            self.buffer.Unmap(0, None);
        }
        Some(out)
    }
}

/// `title`'s pixel over `ours`: the background's colour is ours, what is far
/// from it the title's, and between the two (a letter's soft edge: the
/// letter's colour mixed with the background's) the letter's colour mixed
/// with ours as much.
fn over(ours: [u8; 3], title: [u8; 3]) -> [u8; 3] {
    let screen = crate::start::SCREEN;
    let apart = (0..3).map(|i| (i32::from(title[i]) - screen[i]).abs()).max().unwrap_or(0);
    if apart < 6 {
        return ours;
    }
    // How much of the pixel is the letter, a white one's distance being all of it.
    let share = (apart as f32 / 200.0).min(1.0);
    std::array::from_fn(|i| {
        let letter = (screen[i] as f32 + (f32::from(title[i]) - screen[i] as f32) / share).clamp(0.0, 255.0);
        (f32::from(ours[i]) + (letter - f32::from(ours[i])) * share).round() as u8
    })
}


/// The picture with the prompts over it, kept beside the picture's file once
/// made (`<file>.start-<width>x<height>-<format>.bin`): the prompts come
/// seconds into a run, when the title first draws its screen, and do not
/// move, so the next run shows them from its first present. The file names
/// the picture's size and time: another picture makes it anew.
mod kept {
    use std::path::PathBuf;

    const MAGIC: &[u8; 8] = b"VSTART01";
    const HEAD: usize = 8 + 4 * 4 + 8 * 2;

    fn file((width, height): (u32, u32), format: i32) -> Option<(PathBuf, [u64; 2])> {
        let picture = PathBuf::from(std::env::var_os("VICTORY_SPLASH").filter(|p| !p.is_empty())?);
        let about = std::fs::metadata(&picture).ok()?;
        let changed = about.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        let mut name = picture.into_os_string();
        name.push(format!(".start-{width}x{height}-{format}.bin"));
        Some((PathBuf::from(name), [about.len(), changed]))
    }

    fn head((width, height): (u32, u32), format: i32, pitch: u32, stamp: [u64; 2]) -> Vec<u8> {
        let mut head = MAGIC.to_vec();
        for part in [width, height, format as u32, pitch] {
            head.extend(part.to_le_bytes());
        }
        for part in stamp {
            head.extend(part.to_le_bytes());
        }
        head
    }

    /// The kept bytes for a swap chain of that size, format and row pitch.
    pub(super) fn read(size: (u32, u32), format: i32, pitch: u32) -> Option<Vec<u8>> {
        let (path, stamp) = file(size, format)?;
        let mut bytes = std::fs::read(path).ok()?;
        let fits = bytes.len() == HEAD + pitch as usize * size.1 as usize && bytes[..HEAD] == head(size, format, pitch, stamp)[..];
        fits.then(|| bytes.split_off(HEAD))
    }

    /// Keeps them, on a thread of its own (tens of megabytes).
    pub(super) fn write(size: (u32, u32), format: i32, pitch: u32, bytes: Vec<u8>) {
        let Some((path, stamp)) = file(size, format) else { return };
        let mut all = head(size, format, pitch, stamp);
        let _ = std::thread::Builder::new().name("start picture".into()).spawn(move || {
            all.extend(bytes);
            if let Err(error) = std::fs::write(&path, all) {
                tracing::warn!(%error, ?path, "the start picture with the prompts could not be kept");
            }
        });
    }
}

/// The start's picture of a presenter.
pub(super) struct Splash {
    /// Read at the first present of the start.
    picture: Option<Option<Picture>>,
    buffer: Option<Buffer>,
    /// Made at the first present of the start; `Some(None)`: the format is not read.
    sampler: Option<Option<Sampler>>,
    /// Presents the first screen has been on in a row.
    on: usize,
    /// The title's first screen, copied out to be cut out over the picture.
    grab: Option<Grab>,
    /// The picture with the screen's prompts over it: shown once made.
    keyed: Option<Buffer>,
    /// That cannot be made (the format, memory): the picture alone stays.
    unkeyed: bool,
    /// The kept picture with the prompts was looked for.
    looked: bool,
    /// Presents since the start was over.
    after: u32,
}

// SAFETY: a free-threaded resource; its memory is written once, before the card is told of it.
unsafe impl Send for Splash {}

impl Splash {
    pub(super) fn new() -> Splash {
        Splash { picture: None, buffer: None, sampler: None, on: 0, grab: None, keyed: None, unkeyed: false, looked: false, after: 0 }
    }

    /// Records the copy of the picture over `back`, a buffer of the swap
    /// chain of that size and format in the state to be copied into.
    /// `title`: the title's picture of that size and its format, in the state
    /// to be copied from; `None` when it is not (two planes composed).
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        title: Option<(&ID3D12Resource, DXGI_FORMAT)>,
    ) {
        if !crate::start::pending() {
            if self.buffer.is_some() || self.picture.is_some() || self.sampler.is_some() || self.keyed.is_some() {
                self.after += 1;
                if self.after > KEPT {
                    (self.buffer, self.picture, self.sampler) = (None, None, None);
                    (self.grab, self.keyed) = (None, None);
                }
            }
            return;
        }
        // Not the title's: the frame recorder leaves it out.
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let screen = title.and_then(|(texture, format)| {
            let sampler = self.sampler.get_or_insert_with(|| Sampler::new(host, format)).as_mut()?;
            // Before the first is read: not the screen yet.
            Some(sampler.format == format && sampler.sample(list, texture, (width, height)).unwrap_or(false))
        });
        crate::start::presented(crate::draw::drawn(), screen);
        if !crate::start::pending() {
            return;
        }
        let Some(picture) = self.picture.get_or_insert_with(picture) else { return };
        crate::start::music();
        // The picture with the prompts over it, kept by an earlier run: shown from the first present.
        if !std::mem::replace(&mut self.looked, true)
            && let Some(bytes) = bpp(format)
        {
            let pitch = (width * bytes as u32).next_multiple_of(256);
            self.keyed = kept::read((width, height), format.0, pitch).and_then(|kept| {
                let (upload, memory) = host.upload_buffer(kept.len() as u64)?;
                // SAFETY: a mapped upload buffer of that size.
                unsafe { std::ptr::copy_nonoverlapping(kept.as_ptr(), memory, kept.len()) };
                Some(Buffer { format, size: (width, height), pitch, upload })
            });
        }
        let have = self.keyed.as_ref().is_some_and(|k| (k.format, k.size) == (format, (width, height)));
        if !have && self.buffer.as_ref().is_none_or(|b| (b.format, b.size) != (format, (width, height))) {
            // (What the card may still read stays, as the panel's.)
            std::mem::forget(self.buffer.take());
            let Some(bytes) = bpp(format) else {
                self.picture = Some(None);
                return;
            };
            let pitch = (width * bytes as u32).next_multiple_of(256);
            let Some((upload, memory)) = host.upload_buffer(u64::from(pitch) * u64::from(height)) else {
                self.picture = Some(None);
                return;
            };
            let packed = picture.pack((width as usize, height as usize), format, pitch as usize);
            // SAFETY: a mapped upload buffer of the picture's size.
            unsafe { std::ptr::copy_nonoverlapping(packed.as_ptr(), memory, packed.len()) };
            self.buffer = Some(Buffer { format, size: (width, height), pitch, upload });
        }
        // The first screen's prompts over the picture: the screen is copied
        // out once it has been on a moment, and cut out once that can be read.
        self.on = if crate::start::on_screen() { self.on + 1 } else { 0 };
        if !have && !self.unkeyed && self.on > 0 {
            match (&self.grab, title) {
                (None, Some((texture, title_format))) if self.on >= SETTLED => {
                    self.grab = Grab::new(host, list, texture, title_format, (width, height), self.on);
                    self.unkeyed = self.grab.is_none();
                }
                (Some(grab), _) if self.on >= grab.due => {
                    let size = (width as usize, height as usize);
                    let pitch = (width * bpp(format).unwrap_or(4) as u32).next_multiple_of(256);
                    let made = grab.keyed(picture, size, format, pitch as usize).and_then(|keyed| {
                        let (upload, memory) = host.upload_buffer(keyed.len() as u64)?;
                        // SAFETY: a mapped upload buffer of that size.
                        unsafe { std::ptr::copy_nonoverlapping(keyed.as_ptr(), memory, keyed.len()) };
                        kept::write((width, height), format.0, pitch, keyed);
                        Some(Buffer { format, size: (width, height), pitch, upload })
                    });
                    (self.unkeyed, self.keyed, self.grab) = (made.is_none(), made, None);
                }
                _ => {}
            }
        } else if self.on == 0 && self.grab.is_some() {
            // The screen went before it could be read: what was copied may not be it.
            self.grab = None;
        }
        let keyed = self.keyed.as_ref().filter(|k| (k.format, k.size) == (format, (width, height)));
        let Some(buffer) = keyed.or(self.buffer.as_ref()) else { return };
        // SAFETY: an open list and live resources; the picture is the back buffer's size.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer.upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: width,
                            Height: height,
                            Depth: 1,
                            RowPitch: buffer.pitch,
                        },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2 x 2 file, 24 bit, rows bottom first: red green / blue white from the top.
    fn two_by_two() -> Vec<u8> {
        let mut file = vec![0u8; 54];
        file[..2].copy_from_slice(b"BM");
        file[10..14].copy_from_slice(&54u32.to_le_bytes());
        file[14..18].copy_from_slice(&40u32.to_le_bytes());
        file[18..22].copy_from_slice(&2i32.to_le_bytes());
        file[22..26].copy_from_slice(&2i32.to_le_bytes());
        file[28..30].copy_from_slice(&24u16.to_le_bytes());
        // Blue, green, red; each row padded to 8 bytes.
        file.extend([255, 0, 0, 255, 255, 255, 0, 0]);
        file.extend([0, 0, 255, 0, 255, 0, 0, 0]);
        file
    }

    #[test]
    fn the_prompts_are_cut_out_over_the_picture() {
        let ours = [200, 100, 50];
        // The background (and its noise) is ours; a white letter the title's.
        assert_eq!(over(ours, [32, 32, 44]), ours);
        assert_eq!(over(ours, [35, 30, 46]), ours);
        assert_eq!(over(ours, [255, 255, 255]), [255, 255, 255]);
        // A letter's edge, half white half background: half white half ours.
        let edge = over(ours, [143, 143, 149]);
        assert!(edge[0] > 215 && edge[0] < 240 && edge[1] > 165 && edge[1] < 190 && edge[2] > 140 && edge[2] < 165, "{edge:?}");
    }

    #[test]
    fn a_bmp_is_read_from_the_top() {
        let p = Picture::bmp(&two_by_two()).unwrap();
        assert_eq!((p.width, p.height), (2, 2));
        assert_eq!(p.rgb, [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]]);
        assert!(Picture::bmp(b"BM").is_none());
        assert!(Picture::bmp(&two_by_two()[..60]).is_none());
    }

    #[test]
    fn the_picture_fills_a_wider_one_and_keeps_its_corners_colours() {
        let p = Picture::bmp(&two_by_two()).unwrap();
        // Twice as wide as high: the top and bottom rows are cut, the middle is a blend.
        let size = (8, 4);
        assert_eq!(p.at(0, 0, size)[1], 0);
        let (left, right) = (p.at(0, 1, size), p.at(7, 1, size));
        assert!(left[0] > 100 && left[1] == 0 && right[1] == 255);
        let packed = p.pack(size, DXGI_FORMAT_R8G8B8A8_UNORM, 256);
        assert_eq!(packed.len(), 256 * 4);
        assert_eq!(packed[3], 0xFF);
        assert_eq!(&packed[32..36], &[0; 4]);
    }
}
