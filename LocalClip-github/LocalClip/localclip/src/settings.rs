//! User settings, persisted as key/value rows in the `settings` table.

use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    He,
    En,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub max_items: i64,
    pub max_age_days: i64,
    pub max_disk_mb: i64,
    pub pinned_exempt: bool,
    pub pinned_first: bool,
    pub save_images: bool,
    pub honor_exclusion_formats: bool,
    pub clear_on_exit: bool,
    pub clear_on_lock: bool,
    pub plain_digits: bool,
    pub sort_by_use: bool,
    pub hotkey_mods: u32,
    pub hotkey_vk: u32,
    pub theme: Theme,
    pub lang: Lang,
}

// MOD_CONTROL | MOD_SHIFT, 'V'
pub const DEFAULT_HOTKEY_MODS: u32 = 0x0002 | 0x0004;
pub const DEFAULT_HOTKEY_VK: u32 = 0x56;

pub const MAX_ITEMS_LIMIT: i64 = 10_000;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            max_items: 500,
            max_age_days: 30,
            max_disk_mb: 500,
            pinned_exempt: true,
            pinned_first: false,
            save_images: true,
            honor_exclusion_formats: true,
            clear_on_exit: false,
            clear_on_lock: false,
            plain_digits: false,
            sort_by_use: false,
            hotkey_mods: DEFAULT_HOTKEY_MODS,
            hotkey_vk: DEFAULT_HOTKEY_VK,
            theme: Theme::System,
            lang: Lang::He,
        }
    }
}

fn get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

fn get_i64(conn: &Connection, key: &str, def: i64) -> i64 {
    get(conn, key).and_then(|v| v.parse().ok()).unwrap_or(def)
}

fn get_bool(conn: &Connection, key: &str, def: bool) -> bool {
    get(conn, key).map(|v| v == "1").unwrap_or(def)
}

impl Settings {
    /// Like `load`, but fails if the settings table cannot be read (instead of
    /// silently returning defaults, which would e.g. replace the user's hotkey).
    pub fn try_load(conn: &Connection) -> rusqlite::Result<Settings> {
        conn.query_row("SELECT count(*) FROM settings", [], |r| r.get::<_, i64>(0))?;
        Ok(Settings::load(conn))
    }

    pub fn load(conn: &Connection) -> Settings {
        let d = Settings::default();
        let theme = match get(conn, "theme").as_deref() {
            Some("light") => Theme::Light,
            Some("dark") => Theme::Dark,
            _ => Theme::System,
        };
        let lang = match get(conn, "lang").as_deref() {
            Some("en") => Lang::En,
            _ => Lang::He,
        };
        let mut s = Settings {
            max_items: get_i64(conn, "max_items", d.max_items),
            max_age_days: get_i64(conn, "max_age_days", d.max_age_days),
            max_disk_mb: get_i64(conn, "max_disk_mb", d.max_disk_mb),
            pinned_exempt: get_bool(conn, "pinned_exempt", d.pinned_exempt),
            pinned_first: get_bool(conn, "pinned_first", d.pinned_first),
            save_images: get_bool(conn, "save_images", d.save_images),
            honor_exclusion_formats: get_bool(conn, "honor_exclusion_formats", d.honor_exclusion_formats),
            clear_on_exit: get_bool(conn, "clear_on_exit", d.clear_on_exit),
            clear_on_lock: get_bool(conn, "clear_on_lock", d.clear_on_lock),
            plain_digits: get_bool(conn, "plain_digits", d.plain_digits),
            sort_by_use: get_bool(conn, "sort_by_use", d.sort_by_use),
            hotkey_mods: get_i64(conn, "hotkey_mods", d.hotkey_mods as i64) as u32,
            hotkey_vk: get_i64(conn, "hotkey_vk", d.hotkey_vk as i64) as u32,
            theme,
            lang,
        };
        s.sanitize();
        s
    }

    pub fn sanitize(&mut self) {
        self.max_items = self.max_items.clamp(10, MAX_ITEMS_LIMIT);
        self.max_age_days = self.max_age_days.clamp(0, 3650);
        self.max_disk_mb = self.max_disk_mb.clamp(10, 100_000);
        if self.hotkey_vk == 0 {
            self.hotkey_vk = DEFAULT_HOTKEY_VK;
            self.hotkey_mods = DEFAULT_HOTKEY_MODS;
        }
    }

    pub fn save(&self, conn: &Connection) -> rusqlite::Result<()> {
        let b = |v: bool| if v { "1".to_string() } else { "0".to_string() };
        let pairs: Vec<(&str, String)> = vec![
            ("max_items", self.max_items.to_string()),
            ("max_age_days", self.max_age_days.to_string()),
            ("max_disk_mb", self.max_disk_mb.to_string()),
            ("pinned_exempt", b(self.pinned_exempt)),
            ("pinned_first", b(self.pinned_first)),
            ("save_images", b(self.save_images)),
            ("honor_exclusion_formats", b(self.honor_exclusion_formats)),
            ("clear_on_exit", b(self.clear_on_exit)),
            ("clear_on_lock", b(self.clear_on_lock)),
            ("plain_digits", b(self.plain_digits)),
            ("sort_by_use", b(self.sort_by_use)),
            ("hotkey_mods", self.hotkey_mods.to_string()),
            ("hotkey_vk", self.hotkey_vk.to_string()),
            (
                "theme",
                match self.theme {
                    Theme::System => "system",
                    Theme::Light => "light",
                    Theme::Dark => "dark",
                }
                .to_string(),
            ),
            ("lang", if self.lang == Lang::En { "en" } else { "he" }.to_string()),
        ];
        let tx = conn.unchecked_transaction()?;
        for (k, v) in pairs {
            tx.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![k, v],
            )?;
        }
        tx.commit()
    }

    pub fn max_disk_bytes(&self) -> i64 {
        self.max_disk_mb * 1024 * 1024
    }
}
