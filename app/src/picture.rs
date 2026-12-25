//! 画面的压缩和还原：找出变化的横条，几个核心同时压缩。
//!
//! 大面积变化时先发得快一点，画面停下来以后再把那几条补成高清。
use crate::geometry::fit;
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::ops::Range;
use std::thread;
use std::time::{Duration, Instant};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

const BAND: usize = 64;
/// 收到的画面最大边长，防止坏数据占光内存。
const MAX_SIDE: usize = 8192;

/// 每像素 4 字节，顺序是蓝绿红空。
#[derive(Clone, Default, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Image {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, data: vec![0; width * height * 4] }
    }

    /// 缩小到 limit 以内。缩小很多时取平均，字才不会断开。
    pub fn shrink(self, limit: (u32, u32)) -> Self {
        let (width, height) = fit((self.width as u32, self.height as u32), limit);
        let (width, height) = (width as usize, height as usize);
        if (width, height) == (self.width, self.height) {
            return self;
        }
        let mut small = Self::new(width, height);
        // 每个目标像素对应原图的一小段；段与段之间按重叠多少加权
        let spans = |from: usize, to: usize| -> Vec<Vec<(usize, u32)>> {
            let step = from as f64 / to as f64;
            let one = |i: usize| {
                let (start, end) = (i as f64 * step, ((i + 1) as f64 * step).min(from as f64));
                let part = |p: usize| (end.min((p + 1) as f64) - start.max(p as f64)) / (end - start);
                let mut list: Vec<_> =
                    (start as usize..(end.ceil() as usize).min(from)).map(|p| (p, (part(p) * 256.0).round() as u32)).collect();
                let sum: u32 = list.iter().map(|v| v.1).sum();
                let big = list.iter_mut().max_by_key(|v| v.1).unwrap();
                big.1 = big.1 + 256 - sum;
                list
            };
            (0..to).map(one).collect()
        };
        let (columns, rows) = (spans(self.width, width), spans(self.height, height));
        let (source, stride) = (&self.data, self.width * 4);
        let per = height.div_ceil(cores());
        thread::scope(|scope| {
            for (part, rows) in small.data.chunks_mut(per * width * 4).zip(rows.chunks(per)) {
                let columns = &columns;
                scope.spawn(move || {
                    let mut line = vec![0u32; stride];
                    for (target, row) in part.chunks_mut(width * 4).zip(rows) {
                        line.fill(0);
                        for (y, weight) in row {
                            for (sum, value) in line.iter_mut().zip(&source[y * stride..][..stride]) {
                                *sum += *value as u32 * weight;
                            }
                        }
                        for (pixel, column) in target.chunks_exact_mut(4).zip(columns) {
                            for (c, out) in pixel.iter_mut().enumerate() {
                                *out = (column.iter().map(|(x, weight)| line[x * 4 + c] * weight).sum::<u32>() >> 16) as u8;
                            }
                        }
                    }
                });
            }
        });
        small
    }
}

fn cores() -> usize {
    thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8)
}

/// 画面里的一块。
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    /// 红绿蓝透明，可以直接交给显卡。
    pub data: Vec<u8>,
}

/// 记得上一帧，每次只压缩变化的部分。
pub struct Compressor {
    last: Image,
    /// 哪几条是用较低画质发的，等画面停下来再补。
    rough: Vec<bool>,
    changed: Instant,
    settle: Duration,
}

impl Default for Compressor {
    fn default() -> Self {
        Self { last: Image::default(), rough: vec![], changed: Instant::now(), settle: Duration::from_millis(200) }
    }
}

type Job = (usize, Range<usize>);

fn band_range(image: &Image, band: usize) -> Range<usize> {
    let size = BAND * image.width * 4;
    band * size..((band + 1) * size).min(image.data.len())
}

fn compress(image: &Image, jobs: &[Job], quick: bool) -> Vec<u8> {
    let stride = image.width * 4;
    let one = |(band, columns): &Job| {
        let rows = &image.data[band_range(image, *band)];
        let mut part = Vec::new();
        if columns.len() < image.width {
            part.reserve(columns.len() * 4 * BAND);
            rows.chunks_exact(stride).for_each(|r| part.extend_from_slice(&r[columns.start * 4..columns.end * 4]));
        }
        let part = if part.is_empty() { rows } else { &part }; // 整条都变了就不用另外抄一份
        let (width, height) = (columns.len(), rows.len() / stride);
        let mut out = Vec::with_capacity(part.len() / 8 + 1024);
        for value in [columns.start, band * BAND, width, height] {
            out.extend((value as u16).to_be_bytes());
        }
        out.extend([0; 4]);
        let mut encoder = Encoder::new(&mut out, if quick { 78 } else { 92 });
        encoder.set_sampling_factor(if quick { SamplingFactor::F_2_2 } else { SamplingFactor::F_1_1 });
        encoder.encode(part, width as u16, height as u16, ColorType::Bgra).expect("尺寸都在范围内");
        let length = (out.len() - 12) as u32;
        out[8..12].copy_from_slice(&length.to_be_bytes());
        out
    };
    let mut message: Vec<u8> = [image.width, image.height].iter().flat_map(|v| (*v as u16).to_be_bytes()).collect();
    in_parallel(jobs, one).into_iter().for_each(|part| message.extend(part));
    message
}

fn changed_columns(old: &[u8], new: &[u8], stride: usize) -> Option<Range<usize>> {
    let (mut left, mut right) = (stride, 0);
    for (a, b) in old.chunks_exact(stride).zip(new.chunks_exact(stride)) {
        if a != b {
            left = left.min(a.iter().zip(b).position(|(a, b)| a != b).unwrap());
            right = right.max(stride - a.iter().zip(b).rev().position(|(a, b)| a != b).unwrap());
        }
    }
    // 压缩以 16 像素为单位，对齐以后边缘不会反复变
    (left < right).then(|| left / 64 * 16..(right.div_ceil(64) * 16).min(stride / 4))
}

impl Compressor {
    /// 返回要发送的内容；没有变化时返回 None。
    pub fn next(&mut self, image: Image, whole: bool) -> Option<Vec<u8>> {
        let (width, height) = (image.width, image.height);
        let whole = whole || (width, height) != (self.last.width, self.last.height);
        let bands = height.div_ceil(BAND);
        let changed = |band: usize| {
            let range = band_range(&image, band);
            if whole { Some(0..width) } else { changed_columns(&self.last.data[range.clone()], &image.data[range], width * 4) }
        };
        let jobs: Vec<Job> = (0..bands).filter_map(|band| Some((band, changed(band)?))).collect();
        self.last = image;
        if jobs.is_empty() {
            return self.refine();
        }
        let area: usize = jobs.iter().map(|(_, columns)| columns.len() * BAND).sum();
        let quick = area * 3 > width * height;
        self.rough.resize(bands, false);
        for (band, columns) in &jobs {
            // 只重发了一部分的话，这一条剩下的可能还是粗糙的
            self.rough[*band] = quick || (self.rough[*band] && columns.len() < width);
        }
        self.changed = Instant::now();
        Some(compress(&self.last, &jobs, quick))
    }

    /// 画面停下来以后，把粗糙的部分补成高清，只补一次。
    pub fn refine(&mut self) -> Option<Vec<u8>> {
        if !self.rough.contains(&true) || self.changed.elapsed() < self.settle {
            return None;
        }
        let rough = std::mem::take(&mut self.rough);
        let jobs: Vec<Job> = (0..rough.len()).filter(|b| rough[*b]).map(|b| (b, 0..self.last.width)).collect();
        Some(compress(&self.last, &jobs, false))
    }
}

fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 {
        return items.iter().map(work).collect();
    }
    // 轮流分配：复杂的内容往往挤在一起，这样各个核心的活差不多多
    let count = cores().min(items.len());
    let work = &work;
    let mut lists: Vec<_> = thread::scope(|scope| {
        let start = |n: usize| scope.spawn(move || items.iter().skip(n).step_by(count).map(work).collect::<Vec<_>>());
        let threads: Vec<_> = (0..count).map(start).collect();
        threads.into_iter().map(|t| t.join().unwrap().into_iter()).collect()
    });
    (0..items.len()).map(|i| lists[i % count].next().unwrap()).collect()
}

/// 还原收到的内容：(整幅宽, 整幅高, 各块)。内容不合格时返回 None。
pub fn expand(message: &[u8]) -> Option<(usize, usize, Vec<Patch>)> {
    let number = |at: usize| Some(u16::from_be_bytes(message.get(at..at + 2)?.try_into().ok()?) as usize);
    let (width, height) = (number(0)?, number(2)?);
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let (mut parts, mut at) = (vec![], 4);
    while at < message.len() {
        let place = [number(at)?, number(at + 2)?, number(at + 4)?, number(at + 6)?];
        let length = u32::from_be_bytes(message.get(at + 8..at + 12)?.try_into().ok()?) as usize;
        if place[0] + place[2] > width || place[1] + place[3] > height {
            return None;
        }
        parts.push((place, message.get(at + 12..(at + 12).checked_add(length)?)?));
        at += 12 + length;
    }
    let decode = |([x, y, w, h], data): &([usize; 4], &[u8])| {
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
        let options = options.set_max_width(*w).set_max_height(*h);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(*data), options);
        let data = decoder.decode().ok()?;
        (decoder.dimensions()? == (*w, *h) && data.len() == w * h * 4)
            .then_some(Patch { x: *x, y: *y, width: *w, height: *h, data })
    };
    let patches = in_parallel(&parts, decode).into_iter().collect::<Option<Vec<_>>>()?;
    Some((width, height, patches))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(width: usize, height: usize, colour: [u8; 4]) -> Image {
        Image { width, height, data: colour.repeat(width * height) }
    }

    fn near(a: &[u8], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 6)
    }

    #[test]
    fn only_changes_are_sent() {
        let (mut compressor, mut image) = (Compressor { settle: Duration::ZERO, ..Default::default() }, plain(1000, 700, [200, 100, 20, 0]));
        let (width, height, patches) = expand(&compressor.next(image.clone(), false).unwrap()).unwrap();
        assert_eq!((width, height, patches.len()), (1000, 700, 11));
        assert!(patches.iter().all(|p| near(&p.data[..3], [20, 100, 200]))); // 蓝绿红变成红绿蓝
        while compressor.next(image.clone(), false).is_some() {} // 补高清
        assert!(compressor.next(image.clone(), false).is_none());
        image.data[(130 * 1000 + 500) * 4..][..4].copy_from_slice(&[0, 0, 255, 0]);
        let (_, _, patches) = expand(&compressor.next(image.clone(), false).unwrap()).unwrap();
        let p = &patches[0];
        assert_eq!((patches.len(), p.x, p.y, p.width, p.height), (1, 496, 128, 16, 64));
        assert_eq!(expand(&compressor.next(image, true).unwrap()).unwrap().2.len(), 11);
    }

    #[test]
    fn rough_picture_is_refined_once() {
        let mut compressor = Compressor { settle: Duration::ZERO, ..Default::default() };
        compressor.next(plain(640, 480, [0; 4]), false);
        let busy = plain(640, 480, [9, 200, 9, 0]);
        let first = compressor.next(busy.clone(), false).unwrap();
        let second = compressor.next(busy.clone(), false).unwrap();
        assert_eq!(expand(&first).unwrap().2.len(), expand(&second).unwrap().2.len());
        assert!(compressor.next(busy, false).is_none());
    }

    #[test]
    fn shrinking() {
        let mut image = plain(1600, 900, [10, 20, 30, 0]);
        assert!(image.clone().shrink((1600, 900)) == image);
        let small = image.clone().shrink((800, 800));
        assert_eq!((small.width, small.height), (800, 450));
        assert!(small.data.chunks(4).all(|p| p == [10, 20, 30, 0]));
        for pixel in image.data.chunks_mut(8) {
            pixel.copy_from_slice(&[0, 0, 0, 0, 255, 255, 255, 255]); // 细黑白条变成均匀的灰
        }
        assert!(image.shrink((400, 225)).data.iter().all(|v| (120..=135).contains(v)));
    }

    #[test]
    fn bad_input_is_refused() {
        let good = Compressor::default().next(plain(100, 100, [1; 4]), false).unwrap();
        assert!(expand(&good).is_some());
        for cut in [0, 3, 10, 16, good.len() - 1] {
            assert!(expand(&good[..cut]).is_none(), "{cut}");
        }
        for at in [0, 2, 4, 6, 8, 10, 12] {
            let mut broken = good.clone();
            broken[at] ^= 0xFF;
            assert!(expand(&broken).is_none(), "{at}");
        }
    }
}
