//! 测试用的假桌面：画面颜色可以改，键鼠操作只记下来。
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Move(i32, i32),
    Button(u8, bool),
    Wheel(i32, i32),
    Key(u8, bool),
    Release,
}

pub struct FakeDesktop {
    pub colour: Arc<Mutex<[u8; 4]>>,
    pub locked: Arc<AtomicBool>,
    pub input_blocked: Arc<AtomicBool>,
    pub log: Arc<Mutex<Vec<Action>>>,
}

impl Default for FakeDesktop {
    fn default() -> Self {
        Self {
            colour: Arc::new(Mutex::new([30, 30, 100, 0])),
            locked: Arc::default(),
            input_blocked: Arc::default(),
            log: Arc::default(),
        }
    }
}

struct Screen(Arc<Mutex<[u8; 4]>>, Arc<AtomicBool>, Option<([u8; 4], Area)>);
struct Hand(Arc<Mutex<Vec<Action>>>, Arc<AtomicBool>);

impl Grabber for Screen {
    fn grab(&mut self, area: Area, must: bool) -> Result<Option<Image>, String> {
        if self.1.load(Ordering::SeqCst) {
            return Err("锁屏".into());
        }
        let now = Some((*self.0.lock().unwrap(), area));
        if self.2 == now && !must {
            return Ok(None);
        }
        self.2 = now;
        let (width, height) = (area.width as usize, area.height as usize);
        // 对方按蓝绿红取，这里故意让第三个值是红
        Ok(Some(Image { width, height, data: now.unwrap().0.repeat(width * height) }))
    }
}

impl Hand {
    fn note(&self, action: Action) {
        self.0.lock().unwrap().push(action);
    }
}

impl Injector for Hand {
    fn move_to(&mut self, x: i32, y: i32) {
        self.note(Action::Move(x, y));
    }
    fn button(&mut self, number: u8, down: bool) {
        self.note(Action::Button(number, down));
    }
    fn wheel(&mut self, dx: i32, dy: i32) {
        self.note(Action::Wheel(dx, dy));
    }
    fn key(&mut self, code: u8, down: bool) {
        self.note(Action::Key(code, down));
    }
    fn release_all(&mut self) {
        self.note(Action::Release);
    }
    fn take_blocked(&mut self) -> bool {
        self.1.load(Ordering::SeqCst)
    }
}

impl Desktop for FakeDesktop {
    fn screens(&self) -> Vec<Area> {
        vec![Area::new(0, 0, 1600, 900), Area::new(1600, 0, 800, 600)]
    }
    fn grabber(&self, _fast: bool) -> Box<dyn Grabber> {
        Box::new(Screen(self.colour.clone(), self.locked.clone(), None))
    }
    fn injector(&self) -> Box<dyn Injector> {
        Box::new(Hand(self.log.clone(), self.input_blocked.clone()))
    }
}
