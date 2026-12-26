//! 在本机上假装成电脑 B，不用第二台电脑也能试远程。
//! 用法：cargo run --release --example pretend 配对码 [real]
//! 平时发一幅会动的测试画面，收到的键鼠操作只打印出来；加 real 时发真实桌面。
use serde_json::json;
use shibaflip::desktop::{Desktop, Grabber, Injector};
use shibaflip::geometry::Area;
use shibaflip::host::Host;
use shibaflip::lan::{self, Info, Lan};
use shibaflip::picture::Image;
use std::sync::Arc;
use std::time::Instant;

struct Pretend(Option<Arc<dyn Desktop>>);
struct Moving(Instant);
struct Print;

impl Grabber for Moving {
    fn grab(&mut self, area: Area, _must: bool) -> Result<Option<Image>, String> {
        let (width, height) = (area.width as usize, area.height as usize);
        let shift = self.0.elapsed().as_millis() as usize / 4;
        let mut image = Image::new(width, height);
        for (y, row) in image.data.chunks_exact_mut(width * 4).enumerate() {
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let line = (x + shift) / 60 + y / 60;
                let value = if line % 2 == 0 { 235 } else { 40 + (y * 150 / height) as u8 };
                pixel.copy_from_slice(&[value, value, if x < width / 3 { 200 } else { value }, 0]);
            }
        }
        Ok(Some(image))
    }
}

impl Injector for Print {
    fn move_to(&mut self, x: i32, y: i32) {
        println!("{}", json!({"move": [x, y]}));
    }
    fn button(&mut self, number: u8, down: bool) {
        println!("{}", json!({"button": [number, down]}));
    }
    fn wheel(&mut self, dx: i32, dy: i32) {
        println!("{}", json!({"wheel": [dx, dy]}));
    }
    fn key(&mut self, code: u8, down: bool) {
        println!("{}", json!({"key": [code, down]}));
    }
    fn release_all(&mut self) {
        println!("{}", json!("release"));
    }
}

impl Desktop for Pretend {
    fn screens(&self) -> Vec<Area> {
        self.0.as_ref().map_or_else(|| vec![Area::new(0, 0, 1920, 1080), Area::new(1920, 0, 1280, 720)], |d| d.screens())
    }
    fn grabber(&self, fast: bool) -> Box<dyn Grabber> {
        self.0.as_ref().map_or_else(|| Box::new(Moving(Instant::now())) as Box<dyn Grabber>, |d| d.grabber(fast))
    }
    fn injector(&self) -> Box<dyn Injector> {
        Box::new(Print)
    }
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().is_some_and(|w| w == "pair") {
        // 停在配对那一页，显示数字，等对方来连接；配对好以后就上线
        let (sender, events) = std::sync::mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let notify: shibaflip::Notify = Arc::new(move |event| drop(sender.lock().unwrap().send(event)));
        let offer = shibaflip::pair::Offer { name: "书房".into(), side: "A".into(), ..Default::default() };
        let to = ([127, 0, 0, 1], shibaflip::pair::PORT).into();
        let pair = shibaflip::pair::Pair::start_at(offer, notify, 0, to).unwrap();
        println!("digits {}", pair.digits());
        for event in &events {
            match event {
                shibaflip::Event::Paired(Ok(outcome)) => {
                    println!("paired {} {:?}", outcome.side, outcome.names);
                    return online(&outcome.code, &outcome.side, None);
                }
                _ => println!("digits {}", pair.digits()),
            }
        }
        return;
    }
    let code = words.first().expect("请写上配对码");
    let real = words.get(1).and_then(|_| shibaflip::desktop::current());
    online(code, "B", real);
}

fn online(code: &str, side: &str, real: Option<Arc<dyn Desktop>>) {
    let notify: shibaflip::Notify = Arc::new(|event| println!("{event:?}"));
    let host = Host::start(code, Arc::new(Pretend(real)), notify.clone(), ([127, 0, 0, 1], 0).into()).unwrap();
    let info = Info { side: side.into(), port: host.port(), name: "书房".into(), ..Default::default() };
    let _lan = Lan::start_at(code, info, notify, 0, ([127, 0, 0, 1], lan::PORT).into()).unwrap();
    println!("正在假装成电脑 {side}，按 Ctrl+C 结束");
    loop {
        std::thread::park();
    }
}
