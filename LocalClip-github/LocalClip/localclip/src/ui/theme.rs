//! Light / dark palette. "System" follows the Windows app theme setting.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

use crate::settings::Theme;

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: u32,
    pub card: u32,
    pub card_hover: u32,
    pub input: u32,
    pub border: u32,
    pub text: u32,
    pub subtext: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub chip: u32,
    pub badge_text: u32,
    pub badge_url: u32,
    pub badge_json: u32,
    pub badge_rich: u32,
    pub badge_image: u32,
    pub badge_files: u32,
    pub warn: u32,
}

pub fn system_is_dark() -> bool {
    let mut value: u32 = 1;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok() && value == 0
}

pub fn palette(theme: Theme) -> Palette {
    let dark = match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => system_is_dark(),
    };
    if dark {
        Palette {
            dark,
            bg: 0x1C1C21,
            card: 0x2A2A31,
            card_hover: 0x33333B,
            input: 0x2A2A31,
            border: 0x3A3A44,
            text: 0xECECF1,
            subtext: 0x9C9CA8,
            accent: 0x5B8DEF,
            accent_text: 0xFFFFFF,
            chip: 0x34343D,
            badge_text: 0x6B7280,
            badge_url: 0x2E7DD7,
            badge_json: 0xB7791F,
            badge_rich: 0x8B5CF6,
            badge_image: 0x15976B,
            badge_files: 0xD9534F,
            warn: 0xE5A50A,
        }
    } else {
        Palette {
            dark,
            bg: 0xF4F4F7,
            card: 0xFFFFFF,
            card_hover: 0xF0F3FA,
            input: 0xFFFFFF,
            border: 0xDCDCE3,
            text: 0x1B1B1F,
            subtext: 0x6B6B76,
            accent: 0x2F6FEB,
            accent_text: 0xFFFFFF,
            chip: 0xE7E7EE,
            badge_text: 0x6B7280,
            badge_url: 0x2F6FEB,
            badge_json: 0xB7791F,
            badge_rich: 0x7C3AED,
            badge_image: 0x0F8A5F,
            badge_files: 0xC2410C,
            warn: 0xB45309,
        }
    }
}

pub fn color(rgb: u32) -> D2D1_COLOR_F {
    color_a(rgb, 1.0)
}

pub fn color_a(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a,
    }
}

/// COLORREF (0x00BBGGRR) for GDI controls.
pub fn colorref(rgb: u32) -> windows::Win32::Foundation::COLORREF {
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    windows::Win32::Foundation::COLORREF(r | (g << 8) | (b << 16))
}
