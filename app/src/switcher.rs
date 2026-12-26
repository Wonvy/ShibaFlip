//! 切显示器接口和盒子的顺序。
use crate::lang::{t, tf};
use crate::settings::Settings;
use std::collections::BTreeMap;

/// 切换时要用到的几样东西，测试时可以换成假的。
pub trait Hands {
    fn box_connected(&self) -> bool;
    fn move_box(&self, side: &str);
    /// 返回没有切换成功的显示器名称。
    fn move_monitors(&self, targets: &BTreeMap<String, u8>) -> Vec<String>;
    /// 通知局域网里的其他电脑。None 表示没有打开联动，否则是在线的电脑数量。
    fn tell_others(&self, side: &str) -> Option<usize>;
}

/// 先切显示器，再切键鼠。顺序不能反：键鼠一走，这台电脑就联系不上盒子了。
/// 返回给用户看的话；一切正常时为空，画面已经切走，不需要再说什么。
pub fn flip(settings: &Settings, power: &BTreeMap<String, bool>, hands: &dyn Hands, side: &str, relay: bool) -> String {
    let name = settings.name(side);
    let on_box = if hands.box_connected() { power.get(side).copied() } else { None };
    if on_box == Some(false) {
        return tf("{} 没有通电或没接线", &[&name]);
    }
    let targets = settings.targets(side);
    // 先通知别人：键鼠或画面切走后，这台电脑可能马上休眠
    let others = if relay { hands.tell_others(side) } else { None };
    if targets.is_empty() && on_box.is_none() {
        return match others {
            Some(0) => t("没有发现其他在线的电脑").into(),
            Some(_) => String::new(),
            None if relay => t("请先在设置里选择显示器接口").into(),
            None => String::new(),
        };
    }
    let failed = if targets.is_empty() { vec![] } else { hands.move_monitors(&targets) };
    if on_box.is_some() {
        hands.move_box(side);
    }
    if failed.is_empty() { String::new() } else { tf("没有切换成功：{}", &[&failed.join(t("、"))]) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        log: RefCell<Vec<String>>,
        connected: bool,
        failed: Vec<String>,
        others: Option<usize>,
    }

    impl Hands for Fake {
        fn box_connected(&self) -> bool {
            self.connected
        }
        fn move_box(&self, side: &str) {
            self.log.borrow_mut().push(format!("box {side}"));
        }
        fn move_monitors(&self, targets: &BTreeMap<String, u8>) -> Vec<String> {
            self.log.borrow_mut().push(format!("ddc {targets:?}"));
            self.failed.clone()
        }
        fn tell_others(&self, side: &str) -> Option<usize> {
            self.others.inspect(|_| self.log.borrow_mut().push(format!("lan {side}")))
        }
    }

    fn setup() -> (Settings, BTreeMap<String, bool>, Fake) {
        let mut settings = Settings { count: 5, ..Default::default() };
        settings.inputs.insert("m1".into(), BTreeMap::from([("B".into(), 15), ("E".into(), 18)]));
        let power = BTreeMap::from([("A".into(), true), ("B".into(), true), ("C".into(), false)]);
        (settings, power, Fake { log: RefCell::default(), connected: true, failed: vec![], others: None })
    }

    #[test]
    fn order_and_messages() {
        let (settings, power, mut fake) = setup();
        fake.others = Some(1);
        assert_eq!(flip(&settings, &power, &fake, "B", true), "");
        assert_eq!(fake.log.take(), ["lan B", "ddc {\"m1\": 15}", "box B"]);
        assert!(flip(&settings, &power, &fake, "C", true).contains("没有通电")); // 什么都不动
        assert!(fake.log.take().is_empty());
        flip(&settings, &power, &fake, "B", false); // 局域网传来的，不再转发
        assert_eq!(fake.log.take(), ["ddc {\"m1\": 15}", "box B"]);
        flip(&settings, &power, &fake, "E", false); // 不在盒子上，只切显示器
        assert_eq!(fake.log.take(), ["ddc {\"m1\": 18}"]);
        fake.failed = vec!["Dell".into()];
        assert!(flip(&settings, &power, &fake, "B", false).contains("Dell"));
    }

    #[test]
    fn nothing_configured() {
        let (settings, power, mut fake) = setup();
        fake.connected = false;
        assert!(flip(&settings, &power, &fake, "A", true).contains("设置"));
        fake.others = Some(0);
        assert!(flip(&settings, &power, &fake, "A", true).contains("没有发现"));
    }
}
