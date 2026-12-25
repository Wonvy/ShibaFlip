# ShibaFlip 无线遥控器固件（MicroPython，Seeed XIAO ESP32C3）
# 把本文件、remote_link.py、key.txt 一起保存到遥控器上。
#
# 平时浅睡，按下立刻醒来并广播；一直没人用就进入更省电的深睡。
# 从深睡醒来要重新启动，那一次要多按住一会儿；松手太快就只是唤醒，再按一次即可。
import time

import bluetooth
import esp32
import machine
from machine import Pin

import remote_link

PIN_BUTTON_A, PIN_BUTTON_B, PIN_BUTTON_C = 3, 4, 5
PIN_BUTTON_D, PIN_BUTTON_E, PIN_BUTTON_F = 2, 6, 7
SEND_MS = 500
SEND_INTERVAL_US = 20000
DEEP_SLEEP_AFTER_MS = 4 * 60 * 60 * 1000
SETUP_MS = 5000            # 刚插电时保持清醒，方便用 Thonny 连接


def send(key, counter, index):
    ble = bluetooth.BLE()
    ble.active(True)
    ble.gap_advertise(SEND_INTERVAL_US, remote_link.pack(key, counter.next(), index), connectable=False)
    time.sleep_ms(SEND_MS)
    ble.gap_advertise(None)
    ble.active(False)      # 睡眠前必须关掉蓝牙


def pressed(buttons):
    """返回按下的是第几个键，没有则返回 None。"""
    for index, button in enumerate(buttons):
        if not button.value():
            return index
    return None


def wait_release(buttons):
    stable = 0
    while stable < 30:
        stable = stable + 5 if pressed(buttons) is None else 0
        time.sleep_ms(5)


def handle(key, counter, buttons):
    index = pressed(buttons)
    if index is not None:
        send(key, counter, index)
        wait_release(buttons)


def run():
    pins = (PIN_BUTTON_A, PIN_BUTTON_B, PIN_BUTTON_C, PIN_BUTTON_D, PIN_BUTTON_E, PIN_BUTTON_F)
    buttons = tuple(Pin(p, Pin.IN, Pin.PULL_UP) for p in pins)
    key = remote_link.load_key()
    if key is None:
        print("没有找到 key.txt，或密钥少于 12 位")
        return
    counter = remote_link.Counter()
    esp32.wake_on_gpio(buttons, esp32.WAKEUP_ALL_LOW)
    if machine.reset_cause() == machine.DEEPSLEEP_RESET:
        handle(key, counter, buttons)  # 就是这次按键把它叫醒的
    else:
        time.sleep_ms(SETUP_MS)
    while True:
        started = time.ticks_ms()
        machine.lightsleep(DEEP_SLEEP_AFTER_MS)
        if pressed(buttons) is not None:
            handle(key, counter, buttons)
        elif time.ticks_diff(time.ticks_ms(), started) >= DEEP_SLEEP_AFTER_MS - 1000:
            machine.deepsleep()   # 时间到了也没人按


run()
