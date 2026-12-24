//! Seeed reTerminal E1002: ESP32-S3, 7.3" Spectra 6 e-paper (800×480), battery.
//!
//! Pins, from Seeed's examples for the E1002:
//!   panel   SCK 7, MOSI 9, CS 10, DC 11, RST 12, BUSY 13 (bus shared with the SD card, CS 14)
//!   buttons KEY0 3 (green), KEY1 4, KEY2 5, low when pressed
//!   LED 6 (low = on), buzzer 45, battery ADC 1 (×2, enable 21), I²C SDA 19 / SCL 20
//!   USB is a CH34x serial bridge on UART0 (TX 43, RX 44)

use anyhow::Result;
use esp_idf_svc::hal::adc::attenuation::DB_12;
use esp_idf_svc::hal::adc::oneshot::config::{AdcChannelConfig, Calibration};
use esp_idf_svc::hal::adc::oneshot::{AdcChannelDriver, AdcDriver};
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{AnyIOPin, Gpio43, Gpio44, Output, PinDriver, Pull};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::spi::{config::Config as SpiConfig, SpiDeviceDriver, SpiDriverConfig};
use esp_idf_svc::hal::uart::{config::Config as UartConfig, UartDriver, UART0};
use esp_idf_svc::hal::units::Hertz;

pub use crate::display::spectra6_7in3::{Ink, HEIGHT, ROW_BYTES, WIDTH};

pub type Panel = crate::display::spectra6_7in3::Epd<'static>;

use super::Hardware;

pub const KIND: &str = "seeed_e1002";
pub const NAME: &str = "reTerminal E1002";
pub const ID_PREFIX: &str = "e1002";
/// The green button.
pub const WAKE_PIN: i32 = 3;
/// Lines of at most 38 letters.
pub const HINT_SETUP: [&str; 2] = ["hold a white button and press the", "green one."];
pub const HINT_RETRY: &str = "The green button tries again.";

pub fn take() -> Result<Hardware> {
    let p = Peripherals::take()?;
    let pins = p.pins;

    // LED on while we work.
    let mut led = PinDriver::output(pins.gpio6)?;
    led.set_low()?;

    // A white button held down while the device starts asks for setup mode.
    let key1 = PinDriver::input(pins.gpio4, Pull::Up)?;
    let key2 = PinDriver::input(pins.gpio5, Pull::Up)?;
    let setup_wanted = key1.is_low() || key2.is_low();

    // Battery: half the voltage is on the ADC pin while the measuring switch is on.
    let battery_mv = {
        let mut enable = PinDriver::output(pins.gpio21)?;
        enable.set_high()?;
        FreeRtos::delay_ms(10);
        let adc = AdcDriver::new(p.adc1)?;
        let config = AdcChannelConfig { attenuation: DB_12, calibration: Calibration::Curve, ..Default::default() };
        let mut channel = AdcChannelDriver::new(&adc, pins.gpio1, &config)?;
        let samples = 8;
        let mut sum = 0u32;
        for _ in 0..samples {
            sum += channel.read()? as u32;
        }
        enable.set_low()?;
        2 * sum / samples
    };

    // The SD card sits on the same bus: keep it deselected for as long as the device is awake.
    let mut sd_cs = PinDriver::output(pins.gpio14)?;
    sd_cs.set_high()?;
    core::mem::forget(sd_cs);

    let spi = SpiDeviceDriver::new_single(
        p.spi2,
        pins.gpio7,
        pins.gpio9,
        Option::<AnyIOPin>::None,
        Some(pins.gpio10),
        &SpiDriverConfig::new(),
        &SpiConfig::new().baudrate(Hertz(2_000_000)),
    )?;
    let panel = Panel::new(spi, PinDriver::output(pins.gpio11)?, PinDriver::output(pins.gpio12)?, PinDriver::input(pins.gpio13, Pull::Up)?);

    let serial = Serial { uart: p.uart0, tx: pins.gpio43, rx: pins.gpio44 };

    Ok(Hardware { panel, modem: p.modem, serial: Some(serial), battery_mv, setup_wanted, light: Light(led) })
}

/// The USB socket's serial bridge on UART0, where the log goes too.
pub struct Serial {
    uart: UART0<'static>,
    tx: Gpio43<'static>,
    rx: Gpio44<'static>,
}

impl Serial {
    pub fn open(self) -> Result<UartDriver<'static>> {
        Ok(UartDriver::new(self.uart, self.tx, self.rx, Option::<AnyIOPin>::None, Option::<AnyIOPin>::None, &UartConfig::new().baudrate(Hertz(115_200)))?)
    }
}

/// The LED next to the buttons (low = on).
pub struct Light(PinDriver<'static, Output>);

impl Light {
    pub fn set(&mut self, on: bool) {
        let _ = if on { self.0.set_low() } else { self.0.set_high() };
    }
}
