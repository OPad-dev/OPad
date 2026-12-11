use jiff::Timestamp;
use opad_model::result_anim::ResultAnimations;
use opad_model::{
    CounterState, DeviceConfig, DeviceInfo, SwipeAction, DEFAULT_SWIPE_DOWN, DEFAULT_SWIPE_LEFT,
    DEFAULT_SWIPE_RIGHT, DEFAULT_SWIPE_UP,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use thiserror::Error;

mod tap_stats;
pub use tap_stats::HISTORY_DAYS_KEY;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Migration error: {0}")]
    Migration(String),
    #[error("Storage writes blocked during active gameplay/cooldown")]
    WritesBlocked,
    /// A newer OPad wrote this database (schema version). It is left alone
    /// rather than read as this version's and overwritten with defaults.
    #[error("The database was written by a newer version of OPad (schema v{0}); update OPad")]
    NewerSchema(i64),
}

/// The last migration this app applies (`migrate`)
pub const LATEST_SCHEMA_VERSION: i64 = 19;

/// SQLite says the file is not a database, or a damaged one
fn is_corrupt(e: &StorageError) -> bool {
    matches!(
        e,
        StorageError::Sqlite(rusqlite::Error::SqliteFailure(f, _))
            if matches!(
                f.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            )
    )
}

pub struct Storage {
    conn: Connection,
    writes_allowed: Arc<AtomicBool>,
    /// The last pad [`Self::load_device_state`] was asked for and its
    /// answer. Every status poll asks for the connected pad's (D2-32), and
    /// only [`Self::save_stored_device`] changes one, so it clears this.
    counters_read: RefCell<Option<(String, Option<CounterState>)>>,
}

impl Storage {
    /// Opens or creates the SQLite database at the specified path and runs
    /// pending migrations. A file SQLite reports as corrupt or not a
    /// database is moved aside as `<name>.corrupt-<unix time>` and a fresh
    /// one is started (D8-13): the pad brings its counters back at the next
    /// sync, and retrying the same broken file would keep the daemon without
    /// storage for good.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, StorageError> {
        let path = path.as_ref();
        match Self::open_once(path) {
            Err(e) if is_corrupt(&e) => {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let aside = path.with_extension(format!("db.corrupt-{stamp}"));
                tracing::warn!(
                    "{} is damaged ({e}); moved to {} and starting a new database",
                    path.display(),
                    aside.display()
                );
                std::fs::rename(path, &aside).map_err(|e| {
                    StorageError::Migration(format!("Cannot move the damaged database aside: {e}"))
                })?;
                for side in ["db-wal", "db-shm"] {
                    let _ = std::fs::remove_file(path.with_extension(side));
                }
                Self::open_once(path)
            }
            other => other,
        }
    }

    fn open_once(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                StorageError::Migration(format!("Failed to create storage directory: {}", e))
            })?;
        }

        let conn = Connection::open(path)?;
        // A second reader (opadctl, say) waits for a write instead of failing
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(StorageError::Sqlite(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                Some(check),
            )));
        }

        let storage = Self {
            conn,
            writes_allowed: Arc::new(AtomicBool::new(true)),
            counters_read: RefCell::new(None),
        };
        storage.migrate()?;
        Ok(storage)
    }

    /// Creates an in-memory database instance (primarily for tests)
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        let storage = Self {
            conn,
            writes_allowed: Arc::new(AtomicBool::new(true)),
            counters_read: RefCell::new(None),
        };
        storage.migrate()?;
        Ok(storage)
    }

    pub fn set_writes_allowed(&self, allowed: bool) {
        self.writes_allowed.store(allowed, Ordering::SeqCst);
    }

    pub fn writes_allowed_handle(&self) -> Arc<AtomicBool> {
        self.writes_allowed.clone()
    }

    fn check_writes_allowed(&self) -> Result<(), StorageError> {
        if !self.writes_allowed.load(Ordering::SeqCst) {
            tracing::warn!("Blocked storage write while writes_allowed is false");
            return Err(StorageError::WritesBlocked);
        }
        Ok(())
    }

    fn migrate(&self) -> Result<(), StorageError> {
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL
            );",
            [],
        )?;

        let current_version: Option<i64> = self
            .conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .optional()?
            .flatten();

        let v = current_version.unwrap_or(0);
        if v > LATEST_SCHEMA_VERSION {
            tracing::warn!(
                "opad.db has schema v{v}, newer than this app's v{LATEST_SCHEMA_VERSION}"
            );
            return Err(StorageError::NewerSchema(v));
        }
        if v < 1 {
            self.apply_v1()?;
        }
        if v < 2 {
            self.apply_v2()?;
        }
        if v < 3 {
            self.apply_v3()?;
        }
        if v < 4 {
            self.apply_v4()?;
        }
        if v < 5 {
            self.apply_v5()?;
        }
        if v < 6 {
            self.apply_v6()?;
        }
        if v < 7 {
            self.apply_v7()?;
        }
        if v < 8 {
            self.apply_v8()?;
        }
        if v < 9 {
            self.apply_v9()?;
        }
        if v < 10 {
            self.apply_v10()?;
        }
        if v < 11 {
            self.apply_v11()?;
        }
        if v < 12 {
            self.apply_v12()?;
        }
        if v < 13 {
            self.apply_v13()?;
        }
        if v < 14 {
            self.apply_v14()?;
        }
        if v < 15 {
            self.apply_v15()?;
        }
        if v < 16 {
            self.apply_v16()?;
        }
        if v < 17 {
            self.apply_v17()?;
        }
        if v < 18 {
            self.apply_v18()?;
        }
        if v < 19 {
            self.apply_v19()?;
        }
        Ok(())
    }

    /// v2: configurable key press highlight color for the gameplay screen
    fn apply_v2(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            ALTER TABLE config ADD COLUMN press_color_rgb INTEGER NOT NULL DEFAULT 16711680;
            INSERT INTO schema_migrations (version, applied_at) VALUES (2, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v3: custom screen layouts from the PC designer
    fn apply_v3(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            CREATE TABLE IF NOT EXISTS layouts (
                screen INTEGER PRIMARY KEY,
                json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO schema_migrations (version, applied_at) VALUES (3, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v4: update default gameplay_display_hz from 5 to 10 (§P2-7)
    fn apply_v4(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            UPDATE config SET gameplay_display_hz = 10 WHERE gameplay_display_hz = 5;
            INSERT INTO schema_migrations (version, applied_at) VALUES (4, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v5: normalise legacy tosu_endpoint '/ws' to '/websocket/v2' (§P3-5)
    fn apply_v5(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            UPDATE config SET tosu_endpoint = 'ws://127.0.0.1:24050/websocket/v2' WHERE tosu_endpoint = 'ws://127.0.0.1:24050/ws';
            INSERT INTO schema_migrations (version, applied_at) VALUES (5, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v6: configurable key switch GPIOs (defaults: the original fixed pins)
    fn apply_v6(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            ALTER TABLE config ADD COLUMN key1_gpio INTEGER NOT NULL DEFAULT 14;
            ALTER TABLE config ADD COLUMN key2_gpio INTEGER NOT NULL DEFAULT 9;
            INSERT INTO schema_migrations (version, applied_at) VALUES (6, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v7: host-side state that is neither device config nor counters — the
    /// install identity (§W3-1) and the updaters' settings and check schedules
    /// (§U-0.4, §U-0.6). One key/value table rather than a column per setting,
    /// so adding an updater is not a migration.
    fn apply_v7(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            CREATE TABLE IF NOT EXISTS app_state (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO schema_migrations (version, applied_at) VALUES (7, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v8: update default debounce_us from 3000 to 5000 µs to eliminate switch chatter
    fn apply_v8(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            UPDATE config SET debounce_us = 5000 WHERE debounce_us = 3000;
            INSERT INTO schema_migrations (version, applied_at) VALUES (8, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v12: left/right touchscreen swipe actions, as `SwipeAction` wire values
    /// (defaults: previous / next track) and their keyboard keys
    fn apply_v12(&self) -> Result<(), StorageError> {
        // Re-run safe, like v11: the columns may already be there
        let has_swipes: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('config') WHERE name = 'swipe_left_action'",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute_batch(&format!(
            "BEGIN TRANSACTION;
            {}
            INSERT INTO schema_migrations (version, applied_at) VALUES (12, datetime('now'));
            COMMIT;",
            if has_swipes {
                ""
            } else {
                "ALTER TABLE config ADD COLUMN swipe_left_action INTEGER NOT NULL DEFAULT 2;
                ALTER TABLE config ADD COLUMN swipe_right_action INTEGER NOT NULL DEFAULT 3;
                ALTER TABLE config ADD COLUMN swipe_left_key INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE config ADD COLUMN swipe_right_key INTEGER NOT NULL DEFAULT 0;"
            }
        ))?;
        Ok(())
    }

    /// v13: up/down swipes inverted (0 = swipe up is volume up)
    fn apply_v13(&self) -> Result<(), StorageError> {
        // Re-run safe, like v11
        let has_column: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('config') WHERE name = 'swipe_invert_vertical'",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute_batch(&format!(
            "BEGIN TRANSACTION;
            {}
            INSERT INTO schema_migrations (version, applied_at) VALUES (13, datetime('now'));
            COMMIT;",
            if has_column {
                ""
            } else {
                "ALTER TABLE config ADD COLUMN swipe_invert_vertical INTEGER NOT NULL DEFAULT 0;"
            }
        ))?;
        Ok(())
    }

    /// v14: up/down swipe actions and keys (defaults: volume up / down). The
    /// v13 "up/down inverted" flag becomes swapped volume actions, then goes.
    fn apply_v14(&self) -> Result<(), StorageError> {
        let has_column = |name: &str| -> Result<bool, StorageError> {
            Ok(self.conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info('config') WHERE name = ?1",
                params![name],
                |row| row.get(0),
            )?)
        };
        // Re-run safe, like v11
        let add_actions = if has_column("swipe_up_action")? {
            ""
        } else {
            "ALTER TABLE config ADD COLUMN swipe_up_action INTEGER NOT NULL DEFAULT 7;
            ALTER TABLE config ADD COLUMN swipe_down_action INTEGER NOT NULL DEFAULT 8;
            ALTER TABLE config ADD COLUMN swipe_up_key INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE config ADD COLUMN swipe_down_key INTEGER NOT NULL DEFAULT 0;"
        };
        let drop_invert = if has_column("swipe_invert_vertical")? {
            "UPDATE config SET swipe_up_action = 8, swipe_down_action = 7
                WHERE swipe_invert_vertical != 0;
            ALTER TABLE config DROP COLUMN swipe_invert_vertical;"
        } else {
            ""
        };
        self.conn.execute_batch(&format!(
            "BEGIN TRANSACTION;
            {add_actions}
            {drop_invert}
            INSERT INTO schema_migrations (version, applied_at) VALUES (14, datetime('now'));
            COMMIT;"
        ))?;
        Ok(())
    }

    /// v15: modifiers held with each swipe's key (osu! shortcuts like Ctrl+O)
    fn apply_v15(&self) -> Result<(), StorageError> {
        // Re-run safe, like v11
        let has_column: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('config') WHERE name = 'swipe_up_modifiers'",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute_batch(&format!(
            "BEGIN TRANSACTION;
            {}
            INSERT INTO schema_migrations (version, applied_at) VALUES (15, datetime('now'));
            COMMIT;",
            if has_column {
                ""
            } else {
                "ALTER TABLE config ADD COLUMN swipe_up_modifiers INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE config ADD COLUMN swipe_down_modifiers INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE config ADD COLUMN swipe_left_modifiers INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE config ADD COLUMN swipe_right_modifiers INTEGER NOT NULL DEFAULT 0;"
            }
        ))?;
        Ok(())
    }

    /// v16: the result animation picked per grade
    /// ([`ResultAnimations::to_storage`]; empty = the defaults)
    fn apply_v16(&self) -> Result<(), StorageError> {
        // Re-run safe, like v11
        let has_column: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('config') WHERE name = 'result_animations'",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute_batch(&format!(
            "BEGIN TRANSACTION;
            {}
            INSERT INTO schema_migrations (version, applied_at) VALUES (16, datetime('now'));
            COMMIT;",
            if has_column {
                ""
            } else {
                "ALTER TABLE config ADD COLUMN result_animations TEXT NOT NULL DEFAULT '';"
            }
        ))?;
        Ok(())
    }

    /// v17: Hall Effect V3's key 3 binding and the game keys (the keys that
    /// count toward totals and the tap rate)
    fn apply_v17(&self) -> Result<(), StorageError> {
        // Re-run safe, like v11
        let has_column: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('config') WHERE name = 'game_keys'",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute_batch(&format!(
            "BEGIN TRANSACTION;
            {}
            INSERT INTO schema_migrations (version, applied_at) VALUES (17, datetime('now'));
            COMMIT;",
            if has_column {
                ""
            } else {
                "ALTER TABLE config ADD COLUMN key3_hid_usage INTEGER NOT NULL DEFAULT 6;
                ALTER TABLE config ADD COLUMN game_keys INTEGER NOT NULL DEFAULT 3;"
            }
        ))?;
        Ok(())
    }

    /// v19: pads are stored as `OPAD-<MAC>`. Rows saved from firmware up to
    /// 1.0.0-rc (`OSUPAD-<MAC>`) are renamed, so the same pad keeps its
    /// counters, key 3 count and last-seen time. A pad that already has an
    /// `OPAD-` row keeps that one, which is the newer.
    fn apply_v19(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;
            UPDATE device_state SET device_id = 'OPAD-' || substr(device_id, 8)
            WHERE device_id LIKE 'OSUPAD-%'
              AND NOT EXISTS (
                SELECT 1 FROM device_state AS d
                WHERE d.device_id = 'OPAD-' || substr(device_state.device_id, 8)
              );
            DELETE FROM device_state WHERE device_id LIKE 'OSUPAD-%';
            INSERT INTO schema_migrations (version, applied_at) VALUES (19, datetime('now'));
            COMMIT;",
        )?;
        Ok(())
    }

    /// v18: key 3's lifetime count per pad, so a pad whose NVS was erased gets
    /// it back like keys 1 and 2. NULL until a three-key pad has synced.
    fn apply_v18(&self) -> Result<(), StorageError> {
        // Re-run safe, like v11
        let has_column: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('device_state') WHERE name = 'lifetime_key3'",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute_batch(&format!(
            "BEGIN TRANSACTION;
            {}
            INSERT INTO schema_migrations (version, applied_at) VALUES (18, datetime('now'));
            COMMIT;",
            if has_column {
                ""
            } else {
                "ALTER TABLE device_state ADD COLUMN lifetime_key3 INTEGER;"
            }
        ))?;
        Ok(())
    }

    /// Reads a host-side value written by [`Self::set_app_state`]
    pub fn get_app_state(&self, key: &str) -> Result<Option<String>, StorageError> {
        self.conn
            .query_row(
                "SELECT value FROM app_state WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Writes a host-side value.
    ///
    /// Goes through the same P1-3 write guard as everything else: an updater
    /// recording a check time mid-map is still a storage write.
    pub fn set_app_state(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        self.conn.execute(
            "INSERT INTO app_state (key, value, updated_at)
             VALUES (?1, ?2, datetime('now'))
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![key, value],
        )?;
        Ok(())
    }

    /// Removes a host-side value; removing one that is not there is not an
    /// error. The same P1-3 write guard applies.
    pub fn delete_app_state(&self, key: &str) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        self.conn
            .execute("DELETE FROM app_state WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Custom layout JSON for a screen, if one was saved
    pub fn load_layout(&self, screen: u8) -> Result<Option<String>, StorageError> {
        self.conn
            .query_row(
                "SELECT json FROM layouts WHERE screen = ?1",
                params![screen],
                |row| row.get(0),
            )
            .optional()
            .map_err(StorageError::from)
    }

    pub fn save_layout(&self, screen: u8, json: &str) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        self.conn.execute(
            "INSERT INTO layouts (screen, json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(screen) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
            params![screen, json, Timestamp::now().to_string()],
        )?;
        Ok(())
    }

    pub fn delete_layout(&self, screen: u8) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        self.conn
            .execute("DELETE FROM layouts WHERE screen = ?1", params![screen])?;
        Ok(())
    }

    fn apply_v1(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "BEGIN TRANSACTION;

            CREATE TABLE IF NOT EXISTS device_state (
                device_id TEXT PRIMARY KEY,
                board_profile TEXT NOT NULL,
                firmware_version TEXT,
                counter_generation INTEGER NOT NULL,
                lifetime_key1 INTEGER NOT NULL,
                lifetime_key2 INTEGER NOT NULL,
                last_seen_at TEXT,
                last_sync_at TEXT
            );

            CREATE TABLE IF NOT EXISTS config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                key1_hid_usage INTEGER NOT NULL,
                key2_hid_usage INTEGER NOT NULL,
                debounce_us INTEGER NOT NULL,
                brightness INTEGER NOT NULL,
                display_sleep_seconds INTEGER NOT NULL,
                gameplay_display_hz INTEGER NOT NULL,
                tosu_endpoint TEXT NOT NULL
            );

            INSERT OR IGNORE INTO config (
                id, key1_hid_usage, key2_hid_usage, debounce_us,
                brightness, display_sleep_seconds, gameplay_display_hz, tosu_endpoint
            ) VALUES (
                1, 29, 27, 5000, 100, 600, 10, 'ws://127.0.0.1:24050/websocket/v2'
            );

            INSERT INTO schema_migrations (version, applied_at) VALUES (1, datetime('now'));

            COMMIT;",
        )?;
        Ok(())
    }

    pub fn load_config(&self) -> Result<DeviceConfig, StorageError> {
        self.conn
            .query_row(
                "SELECT key1_hid_usage, key2_hid_usage, debounce_us, brightness,
                    display_sleep_seconds, gameplay_display_hz, tosu_endpoint,
                    key1_gpio, key2_gpio, swipe_left_action, swipe_right_action,
                    swipe_left_key, swipe_right_key, swipe_up_action, swipe_down_action,
                    swipe_up_key, swipe_down_key, swipe_up_modifiers, swipe_down_modifiers,
                    swipe_left_modifiers, swipe_right_modifiers, result_animations,
                    key3_hid_usage, game_keys
             FROM config WHERE id = 1",
                [],
                |row| {
                    Ok(DeviceConfig {
                        key3_hid_usage: row.get(22)?,
                        key3_he: None,
                        game_keys: row.get(23)?,
                        key1_hid_usage: row.get(0)?,
                        key2_hid_usage: row.get(1)?,
                        debounce_us: row.get(2)?,
                        brightness: row.get(3)?,
                        display_sleep_seconds: row.get(4)?,
                        gameplay_display_hz: row.get(5)?,
                        tosu_endpoint: {
                            let ep: String = row.get(6)?;
                            if ep.trim().is_empty() {
                                "ws://127.0.0.1:24050/websocket/v2".to_string()
                            } else {
                                ep
                            }
                        },
                        key1_gpio: row.get(7)?,
                        key2_gpio: row.get(8)?,
                        swipe_left_action: SwipeAction::from_wire(row.get(9)?)
                            .unwrap_or(DEFAULT_SWIPE_LEFT),
                        swipe_right_action: SwipeAction::from_wire(row.get(10)?)
                            .unwrap_or(DEFAULT_SWIPE_RIGHT),
                        swipe_left_key: row.get(11)?,
                        swipe_right_key: row.get(12)?,
                        swipe_up_action: SwipeAction::from_wire(row.get(13)?)
                            .unwrap_or(DEFAULT_SWIPE_UP),
                        swipe_down_action: SwipeAction::from_wire(row.get(14)?)
                            .unwrap_or(DEFAULT_SWIPE_DOWN),
                        swipe_up_key: row.get(15)?,
                        swipe_down_key: row.get(16)?,
                        swipe_up_modifiers: row.get(17)?,
                        swipe_down_modifiers: row.get(18)?,
                        swipe_left_modifiers: row.get(19)?,
                        swipe_right_modifiers: row.get(20)?,
                        result_animations: ResultAnimations::from_storage(
                            &row.get::<_, String>(21)?,
                        ),
                        key1_he: None,
                        key2_he: None,
                    })
                },
            )
            .map_err(StorageError::from)
    }

    pub fn save_config(&self, config: &DeviceConfig) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        self.conn.execute(
            "UPDATE config SET
                key1_hid_usage = ?1,
                key2_hid_usage = ?2,
                debounce_us = ?3,
                brightness = ?4,
                display_sleep_seconds = ?5,
                gameplay_display_hz = ?6,
                tosu_endpoint = ?7,
                key1_gpio = ?8,
                key2_gpio = ?9,
                swipe_left_action = ?10,
                swipe_right_action = ?11,
                swipe_left_key = ?12,
                swipe_right_key = ?13,
                swipe_up_action = ?14,
                swipe_down_action = ?15,
                swipe_up_key = ?16,
                swipe_down_key = ?17,
                swipe_up_modifiers = ?18,
                swipe_down_modifiers = ?19,
                swipe_left_modifiers = ?20,
                swipe_right_modifiers = ?21,
                result_animations = ?22,
                key3_hid_usage = ?23,
                game_keys = ?24
             WHERE id = 1",
            params![
                config.key1_hid_usage,
                config.key2_hid_usage,
                config.debounce_us,
                config.brightness,
                config.display_sleep_seconds,
                config.gameplay_display_hz,
                config.tosu_endpoint,
                config.key1_gpio,
                config.key2_gpio,
                config.swipe_left_action.stored(),
                config.swipe_right_action.stored(),
                config.swipe_left_key,
                config.swipe_right_key,
                config.swipe_up_action.stored(),
                config.swipe_down_action.stored(),
                config.swipe_up_key,
                config.swipe_down_key,
                config.swipe_up_modifiers,
                config.swipe_down_modifiers,
                config.swipe_left_modifiers,
                config.swipe_right_modifiers,
                config.result_animations.to_storage(),
                config.key3_hid_usage,
                config.game_keys,
            ],
        )?;
        Ok(())
    }

    pub fn load_device_state(&self, device_id: &str) -> Result<Option<CounterState>, StorageError> {
        if let Some((id, counters)) = self.counters_read.borrow().as_ref() {
            if id == device_id {
                return Ok(counters.clone());
            }
        }
        let counters = self
            .conn
            .query_row(
                "SELECT device_id, counter_generation, lifetime_key1, lifetime_key2
                 FROM device_state WHERE device_id = ?1",
                params![device_id],
                |row| {
                    let k1: i64 = row.get(2)?;
                    let k2: i64 = row.get(3)?;
                    Ok(CounterState {
                        device_id: row.get(0)?,
                        counter_generation: row.get(1)?,
                        lifetime_key1: k1 as u64,
                        lifetime_key2: k2 as u64,
                        map_key1: 0,
                        map_key2: 0,
                    })
                },
            )
            .optional()?;
        *self.counters_read.borrow_mut() = Some((device_id.to_string(), counters.clone()));
        Ok(counters)
    }

    /// Every pad this PC has seen, the most recently seen first
    pub fn list_device_states(&self) -> Result<Vec<(StoredDevice, CounterState)>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT device_id, board_profile, firmware_version, counter_generation,
                    lifetime_key1, lifetime_key2, last_seen_at
             FROM device_state ORDER BY last_seen_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            let device_id: String = row.get(0)?;
            let firmware_version: Option<String> = row.get(2)?;
            let lifetime_key1: i64 = row.get(4)?;
            let lifetime_key2: i64 = row.get(5)?;
            let device = StoredDevice {
                device_id: device_id.clone(),
                board_profile: row.get(1)?,
                firmware_version: firmware_version.unwrap_or_default(),
                last_seen_at: row.get(6)?,
            };
            let counters = CounterState {
                device_id,
                counter_generation: row.get(3)?,
                lifetime_key1: lifetime_key1 as u64,
                lifetime_key2: lifetime_key2 as u64,
                map_key1: 0,
                map_key2: 0,
            };
            Ok((device, counters))
        })?;

        let mut list = Vec::new();
        for item in rows {
            list.push(item?);
        }
        Ok(list)
    }

    /// The pad this PC saw last
    pub fn load_latest_device_state(
        &self,
    ) -> Result<Option<(StoredDevice, CounterState)>, StorageError> {
        let states = self.list_device_states()?;
        Ok(states.into_iter().next())
    }

    pub fn touch_device_last_seen(&self, device_id: &str) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        let now = Timestamp::now().to_string();
        self.conn.execute(
            "UPDATE device_state SET last_seen_at = ?1 WHERE device_id = ?2",
            params![now, device_id],
        )?;
        Ok(())
    }

    /// Key 3's lifetime count last recorded for this pad; `None` when no
    /// three-key pad with this ID has synced yet
    pub fn load_key3_lifetime(&self, device_id: &str) -> Result<Option<u64>, StorageError> {
        let v: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT lifetime_key3 FROM device_state WHERE device_id = ?1",
                params![device_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(v.flatten().map(|k| k as u64))
    }

    /// Records key 3's lifetime count for a pad already saved with
    /// [`Self::save_device_state`]
    pub fn save_key3_lifetime(&self, device_id: &str, lifetime: u64) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        self.conn.execute(
            "UPDATE device_state SET lifetime_key3 = ?1 WHERE device_id = ?2",
            params![lifetime as i64, device_id],
        )?;
        Ok(())
    }

    pub fn save_device_state(
        &self,
        info: &DeviceInfo,
        counters: &CounterState,
    ) -> Result<(), StorageError> {
        self.save_stored_device(&StoredDevice::from(info), counters)
    }

    /// Records a pad and its counters; `last_seen_at` becomes now
    pub fn save_stored_device(
        &self,
        info: &StoredDevice,
        counters: &CounterState,
    ) -> Result<(), StorageError> {
        self.check_writes_allowed()?;
        // Before the write, so a failed one is read again and not guessed
        *self.counters_read.borrow_mut() = None;
        let now = Timestamp::now().to_string();
        self.conn.execute(
            "INSERT INTO device_state (
                device_id, board_profile, firmware_version, counter_generation,
                lifetime_key1, lifetime_key2, last_seen_at, last_sync_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
            ON CONFLICT(device_id) DO UPDATE SET
                board_profile = excluded.board_profile,
                firmware_version = excluded.firmware_version,
                counter_generation = excluded.counter_generation,
                lifetime_key1 = excluded.lifetime_key1,
                lifetime_key2 = excluded.lifetime_key2,
                last_seen_at = excluded.last_seen_at,
                last_sync_at = excluded.last_sync_at",
            params![
                info.device_id,
                info.board_profile,
                info.firmware_version,
                counters.counter_generation,
                counters.lifetime_key1 as i64,
                counters.lifetime_key2 as i64,
                now,
            ],
        )?;
        Ok(())
    }
}

/// A pad as the database keeps it: only what is stored. What the pad
/// reports on connect (its key count, protocol, module) is not, so it is not
/// here either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDevice {
    pub device_id: String,
    pub board_profile: String,
    /// Empty when never recorded
    pub firmware_version: String,
    /// RFC 3339, when this PC last saw the pad
    pub last_seen_at: Option<String>,
}

impl From<&DeviceInfo> for StoredDevice {
    fn from(info: &DeviceInfo) -> Self {
        Self {
            device_id: info.device_id.clone(),
            board_profile: info.board_profile.clone(),
            firmware_version: info.firmware_version.clone(),
            last_seen_at: None,
        }
    }
}

/// Counter reconciliation algorithm (§13):
/// 1. If generations differ, the newer generation takes precedence.
/// 2. For identical generation, take the maximum valid value for each physical key.
pub fn reconcile_counters(pc: &CounterState, esp: &CounterState) -> CounterState {
    if pc.device_id != esp.device_id && !pc.device_id.is_empty() && !esp.device_id.is_empty() {
        tracing::warn!(
            "Reconciling counters with mismatched device IDs (PC: {}, ESP: {})",
            pc.device_id,
            esp.device_id
        );
    }

    if pc.counter_generation > esp.counter_generation {
        // PC has newer generation (e.g. deliberate reset or imported backup)
        pc.clone()
    } else if esp.counter_generation > pc.counter_generation {
        // ESP has newer generation
        esp.clone()
    } else {
        // Identical generation: maximum valid lifetime counters win
        CounterState {
            device_id: if !pc.device_id.is_empty() {
                pc.device_id.clone()
            } else {
                esp.device_id.clone()
            },
            counter_generation: pc.counter_generation,
            lifetime_key1: pc.lifetime_key1.max(esp.lifetime_key1),
            lifetime_key2: pc.lifetime_key2.max(esp.lifetime_key2),
            map_key1: esp.map_key1,
            map_key2: esp.map_key2,
        }
    }
}

#[cfg(test)]
mod tests {
    /// D8-13: a file that is not a database is moved aside, not retried
    #[test]
    fn a_damaged_database_is_moved_aside_and_a_new_one_started() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opad.db");
        std::fs::write(&path, vec![0x5a; 8192]).unwrap();
        let s = super::Storage::open(&path).expect("a fresh database");
        assert!(s.load_config().is_ok());
        let aside: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("opad.db.corrupt-"))
            .collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
    }
    /// D8-04: a database from a newer OPad is not used as if it were this
    /// one's: opening it fails, so nothing "repairs" it with defaults
    #[test]
    fn a_database_from_a_newer_app_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opad.db");
        drop(super::Storage::open(&path).unwrap());
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (999, 'later')",
            [],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            super::Storage::open(&path),
            Err(super::StorageError::NewerSchema(999))
        ));
    }
    use super::*;

    #[test]
    fn layouts_round_trip() {
        let storage = Storage::open_in_memory().expect("open");
        assert_eq!(storage.load_layout(1).unwrap(), None);
        storage.save_layout(1, "{\"a\":1}").unwrap();
        storage.save_layout(1, "{\"a\":2}").unwrap();
        assert_eq!(
            storage.load_layout(1).unwrap().as_deref(),
            Some("{\"a\":2}")
        );
        storage.delete_layout(1).unwrap();
        assert_eq!(storage.load_layout(1).unwrap(), None);
    }

    #[test]
    fn test_storage_lifecycle() {
        let storage = Storage::open_in_memory().expect("open_in_memory");
        let config = storage.load_config().expect("load_config");
        assert_eq!(config.key1_hid_usage, 29); // 'Z'
        assert_eq!(config.key2_hid_usage, 27); // 'X'
        assert_eq!(config.debounce_us, 5000);
        assert_eq!(config.brightness, 100);
        assert_eq!((config.key1_gpio, config.key2_gpio), (14, 9));
        // v17: key 3 is 'C' and keys 1 and 2 are the game keys until changed
        assert_eq!((config.key3_hid_usage, config.game_keys), (0x06, 0b011));

        let mut updated = config.clone();
        updated.brightness = 85;
        updated.debounce_us = 2500;
        updated.key1_gpio = 21;
        updated.key2_gpio = 2;
        updated.key3_hid_usage = 0x2C; // Space
        updated.game_keys = 0b101; // Z/C
        storage.save_config(&updated).expect("save_config");

        let loaded = storage.load_config().expect("load_config");
        assert_eq!(loaded.brightness, 85);
        assert_eq!(loaded.debounce_us, 2500);
        assert_eq!((loaded.key1_gpio, loaded.key2_gpio), (21, 2));
        assert_eq!((loaded.key3_hid_usage, loaded.game_keys), (0x2C, 0b101));

        let info = DeviceInfo {
            key_count: 2,
            input_module: Default::default(),
            device_id: "test-dev-01".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,
            he_input: false,
            he_calibration: false,
        };
        let counters = CounterState {
            device_id: "test-dev-01".to_string(),
            counter_generation: 1,
            lifetime_key1: 1000,
            lifetime_key2: 2000,
            map_key1: 10,
            map_key2: 20,
        };

        storage
            .save_device_state(&info, &counters)
            .expect("save_state");
        let fetched = storage
            .load_device_state("test-dev-01")
            .expect("load_state")
            .expect("found");

        assert_eq!(fetched.lifetime_key1, 1000);
        assert_eq!(fetched.lifetime_key2, 2000);

        // v18: key 3's count, unknown until saved, kept across a counter save
        assert_eq!(storage.load_key3_lifetime("test-dev-01").unwrap(), None);
        storage.save_key3_lifetime("test-dev-01", 70).unwrap();
        storage
            .save_device_state(&info, &counters)
            .expect("save_state");
        assert_eq!(storage.load_key3_lifetime("test-dev-01").unwrap(), Some(70));
        assert_eq!(storage.load_key3_lifetime("other").unwrap(), None);
    }

    fn stored(device_id: &str) -> StoredDevice {
        StoredDevice {
            device_id: device_id.to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            last_seen_at: None,
        }
    }

    fn counted(device_id: &str, key1: u64) -> CounterState {
        CounterState {
            device_id: device_id.to_string(),
            counter_generation: 1,
            lifetime_key1: key1,
            lifetime_key2: 0,
            map_key1: 0,
            map_key2: 0,
        }
    }

    // GetStatus asks for the connected pad's counters on every poll (D2-32)
    #[test]
    fn a_pads_counters_are_read_from_the_database_once() {
        let storage = Storage::open_in_memory().unwrap();
        storage
            .save_stored_device(&stored("pad-a"), &counted("pad-a", 10))
            .unwrap();
        assert_eq!(
            storage
                .load_device_state("pad-a")
                .unwrap()
                .unwrap()
                .lifetime_key1,
            10
        );

        // Nothing but Storage writes this table; a write behind its back shows
        // that the second read never reached the database
        storage
            .conn
            .execute("UPDATE device_state SET lifetime_key1 = 99", [])
            .unwrap();
        assert_eq!(
            storage
                .load_device_state("pad-a")
                .unwrap()
                .unwrap()
                .lifetime_key1,
            10
        );
    }

    #[test]
    fn a_saved_count_is_what_the_next_read_returns() {
        let storage = Storage::open_in_memory().unwrap();
        storage
            .save_stored_device(&stored("pad-a"), &counted("pad-a", 10))
            .unwrap();
        storage.load_device_state("pad-a").unwrap();
        storage
            .save_stored_device(&stored("pad-a"), &counted("pad-a", 11))
            .unwrap();
        assert_eq!(
            storage
                .load_device_state("pad-a")
                .unwrap()
                .unwrap()
                .lifetime_key1,
            11
        );
    }

    #[test]
    fn a_pad_read_as_unknown_is_found_once_it_is_saved() {
        let storage = Storage::open_in_memory().unwrap();
        assert_eq!(storage.load_device_state("pad-a").unwrap(), None);
        storage
            .save_stored_device(&stored("pad-a"), &counted("pad-a", 10))
            .unwrap();
        assert!(storage.load_device_state("pad-a").unwrap().is_some());
    }

    #[test]
    fn one_pads_remembered_counters_are_never_another_pads() {
        let storage = Storage::open_in_memory().unwrap();
        storage
            .save_stored_device(&stored("pad-a"), &counted("pad-a", 10))
            .unwrap();
        storage
            .save_stored_device(&stored("pad-b"), &counted("pad-b", 20))
            .unwrap();
        assert_eq!(
            storage
                .load_device_state("pad-a")
                .unwrap()
                .unwrap()
                .lifetime_key1,
            10
        );
        assert_eq!(
            storage
                .load_device_state("pad-b")
                .unwrap()
                .unwrap()
                .lifetime_key1,
            20
        );
        assert_eq!(storage.load_device_state("pad-c").unwrap(), None);
        assert_eq!(
            storage
                .load_device_state("pad-a")
                .unwrap()
                .unwrap()
                .lifetime_key1,
            10
        );
    }

    #[test]
    fn test_reconciliation_logic() {
        let pc = CounterState {
            device_id: "dev-a".to_string(),
            counter_generation: 2,
            lifetime_key1: 500,
            lifetime_key2: 800,
            map_key1: 0,
            map_key2: 0,
        };

        let esp = CounterState {
            device_id: "dev-a".to_string(),
            counter_generation: 2,
            lifetime_key1: 750,
            lifetime_key2: 600,
            map_key1: 50,
            map_key2: 30,
        };

        let merged = reconcile_counters(&pc, &esp);
        assert_eq!(merged.lifetime_key1, 750);
        assert_eq!(merged.lifetime_key2, 800);
        assert_eq!(merged.map_key1, 50);

        // Newer generation overrides older higher count
        let pc_newer = CounterState {
            counter_generation: 3,
            lifetime_key1: 10,
            lifetime_key2: 10,
            ..pc.clone()
        };
        let merged2 = reconcile_counters(&pc_newer, &esp);
        assert_eq!(merged2.counter_generation, 3);
        assert_eq!(merged2.lifetime_key1, 10);
    }

    #[test]
    fn test_writes_blocked_guard() {
        let storage = Storage::open_in_memory().expect("open");
        storage.set_writes_allowed(false);

        let config = storage.load_config().expect("read is allowed");
        assert!(matches!(
            storage.save_config(&config),
            Err(StorageError::WritesBlocked)
        ));
        assert!(matches!(
            storage.save_layout(0, "{}"),
            Err(StorageError::WritesBlocked)
        ));
        assert!(matches!(
            storage.delete_layout(0),
            Err(StorageError::WritesBlocked)
        ));

        let info = DeviceInfo {
            key_count: 2,
            input_module: Default::default(),
            device_id: "dev-test".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,
            he_input: false,
            he_calibration: false,
        };
        let counters = CounterState::default();
        assert!(matches!(
            storage.save_device_state(&info, &counters),
            Err(StorageError::WritesBlocked)
        ));

        // Re-enable and verify it works
        storage.set_writes_allowed(true);
        storage.save_config(&config).expect("save should succeed");
    }

    #[test]
    fn test_list_and_load_latest_device_state() {
        let storage = Storage::open_in_memory().expect("open");
        assert!(storage.load_latest_device_state().unwrap().is_none());

        let info1 = DeviceInfo {
            key_count: 2,
            input_module: Default::default(),
            device_id: "dev-01".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,
            he_input: false,
            he_calibration: false,
        };
        let counters1 = CounterState {
            device_id: "dev-01".to_string(),
            counter_generation: 1,
            lifetime_key1: 100,
            lifetime_key2: 200,
            map_key1: 0,
            map_key2: 0,
        };
        storage.save_device_state(&info1, &counters1).unwrap();

        let latest = storage.load_latest_device_state().unwrap().expect("latest");
        assert_eq!(latest.0.device_id, "dev-01");
        assert_eq!(latest.1.lifetime_key1, 100);

        let states = storage.list_device_states().unwrap();
        assert_eq!(states.len(), 1);
        // Only what is stored comes back: no key count or protocol is made up
        assert_eq!(
            (
                latest.0.board_profile.as_str(),
                latest.0.firmware_version.as_str()
            ),
            ("waveshare_esp32s3_touch_lcd_2", "1.0.0")
        );
        assert!(latest.0.last_seen_at.is_some());
    }

    #[test]
    fn test_migration_v4_updates_gameplay_display_hz() {
        let storage = Storage::open_in_memory().expect("open");
        let cfg = storage.load_config().unwrap();
        assert_eq!(cfg.gameplay_display_hz, 10);

        // Manually update to 5, then re-run v4
        storage
            .conn
            .execute("UPDATE config SET gameplay_display_hz = 5 WHERE id = 1", [])
            .unwrap();
        storage
            .conn
            .execute("DELETE FROM schema_migrations WHERE version = 4", [])
            .unwrap();
        storage.apply_v4().unwrap();

        let migrated = storage.load_config().unwrap();
        assert_eq!(migrated.gameplay_display_hz, 10);

        // A custom value (e.g. 20) should not be altered by v4
        storage
            .conn
            .execute(
                "UPDATE config SET gameplay_display_hz = 20 WHERE id = 1",
                [],
            )
            .unwrap();
        storage
            .conn
            .execute("DELETE FROM schema_migrations WHERE version = 4", [])
            .unwrap();
        storage.apply_v4().unwrap();

        let custom = storage.load_config().unwrap();
        assert_eq!(custom.gameplay_display_hz, 20);
    }

    #[test]
    fn test_migration_v5_normalizes_tosu_endpoint() {
        let storage = Storage::open_in_memory().expect("open");
        let cfg = storage.load_config().unwrap();
        assert_eq!(cfg.tosu_endpoint, "ws://127.0.0.1:24050/websocket/v2");

        // Manually update to legacy '/ws', then re-run v5
        storage
            .conn
            .execute(
                "UPDATE config SET tosu_endpoint = 'ws://127.0.0.1:24050/ws' WHERE id = 1",
                [],
            )
            .unwrap();
        storage
            .conn
            .execute("DELETE FROM schema_migrations WHERE version = 5", [])
            .unwrap();
        storage.apply_v5().unwrap();

        let migrated = storage.load_config().unwrap();
        assert_eq!(migrated.tosu_endpoint, "ws://127.0.0.1:24050/websocket/v2");
    }

    #[test]
    fn test_swipe_actions_round_trip_and_migrate() {
        let storage = Storage::open_in_memory().expect("open");
        let config = storage.load_config().unwrap();
        assert_eq!(
            (config.swipe_left_action, config.swipe_right_action),
            (SwipeAction::PrevTrack, SwipeAction::NextTrack)
        );

        let mut updated = config.clone();
        updated.swipe_left_action = SwipeAction::Key;
        updated.swipe_left_key = 0x3B;
        updated.swipe_right_action = SwipeAction::Mute;
        updated.swipe_up_action = SwipeAction::Key;
        updated.swipe_up_key = 0x29;
        updated.swipe_down_action = SwipeAction::VolumeUp;
        updated.swipe_right_modifiers = 0x03;
        storage.save_config(&updated).unwrap();
        assert_eq!(storage.load_config().unwrap(), updated);

        // A database from before swipes gets the defaults
        storage
            .conn
            .execute_batch(
                "ALTER TABLE config DROP COLUMN swipe_left_action;
                 ALTER TABLE config DROP COLUMN swipe_right_action;
                 ALTER TABLE config DROP COLUMN swipe_left_key;
                 ALTER TABLE config DROP COLUMN swipe_right_key;
                 ALTER TABLE config DROP COLUMN swipe_up_action;
                 ALTER TABLE config DROP COLUMN swipe_down_action;
                 ALTER TABLE config DROP COLUMN swipe_up_key;
                 ALTER TABLE config DROP COLUMN swipe_down_key;
                 DELETE FROM schema_migrations WHERE version >= 12;",
            )
            .unwrap();
        storage.migrate().unwrap();
        let migrated = storage.load_config().unwrap();
        assert_eq!(migrated.swipe_left_action, SwipeAction::PrevTrack);
        assert_eq!(migrated.swipe_left_key, 0);
        assert_eq!(migrated.swipe_up_action, SwipeAction::VolumeUp);
        assert_eq!(migrated.swipe_down_action, SwipeAction::VolumeDown);

        // A v13 database with up/down inverted gets swapped volume actions
        storage
            .conn
            .execute_batch(
                "ALTER TABLE config DROP COLUMN swipe_up_action;
                 ALTER TABLE config DROP COLUMN swipe_down_action;
                 ALTER TABLE config DROP COLUMN swipe_up_key;
                 ALTER TABLE config DROP COLUMN swipe_down_key;
                 ALTER TABLE config ADD COLUMN swipe_invert_vertical INTEGER NOT NULL DEFAULT 0;
                 UPDATE config SET swipe_invert_vertical = 1;
                 DELETE FROM schema_migrations WHERE version >= 14;",
            )
            .unwrap();
        storage.migrate().unwrap();
        let migrated = storage.load_config().unwrap();
        assert_eq!(migrated.swipe_up_action, SwipeAction::VolumeDown);
        assert_eq!(migrated.swipe_down_action, SwipeAction::VolumeUp);
    }

    #[test]
    fn test_migration_v6_adds_default_key_gpios() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .conn
            .execute_batch(
                "UPDATE config SET debounce_us = 4000 WHERE id = 1;
                 ALTER TABLE config DROP COLUMN key1_gpio;
                 ALTER TABLE config DROP COLUMN key2_gpio;
                 DELETE FROM schema_migrations WHERE version >= 6;",
            )
            .unwrap();
        storage.migrate().unwrap();

        let migrated = storage.load_config().unwrap();
        assert_eq!((migrated.key1_gpio, migrated.key2_gpio), (14, 9));
        assert_eq!(migrated.debounce_us, 4000);
    }

    #[test]
    fn test_migration_v19_renames_osupad_rows_to_opad() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .conn
            .execute_batch(
                "INSERT INTO device_state (device_id, board_profile, counter_generation,
                    lifetime_key1, lifetime_key2, lifetime_key3)
                 VALUES ('OSUPAD-3CDC75701678', 'waveshare', 15, 3745, 20594, 70),
                        ('OSUPAD-AABBCCDDEEFF', 'waveshare', 2, 1, 1, NULL),
                        ('OPAD-AABBCCDDEEFF', 'waveshare', 9, 500, 600, NULL);
                 DELETE FROM schema_migrations WHERE version >= 19;",
            )
            .unwrap();
        storage.migrate().unwrap();

        let moved = storage
            .load_device_state("OPAD-3CDC75701678")
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                moved.counter_generation,
                moved.lifetime_key1,
                moved.lifetime_key2
            ),
            (15, 3745, 20594)
        );
        assert_eq!(
            storage.load_key3_lifetime("OPAD-3CDC75701678").unwrap(),
            Some(70)
        );
        assert!(storage
            .load_device_state("OSUPAD-3CDC75701678")
            .unwrap()
            .is_none());
        // A pad already stored under OPAD- keeps that row
        let kept = storage
            .load_device_state("OPAD-AABBCCDDEEFF")
            .unwrap()
            .unwrap();
        assert_eq!(kept.counter_generation, 9);
        assert!(storage
            .load_device_state("OSUPAD-AABBCCDDEEFF")
            .unwrap()
            .is_none());
    }

    #[test]
    fn test_migration_v8_updates_default_debounce() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .conn
            .execute_batch(
                "UPDATE config SET debounce_us = 3000 WHERE id = 1;
                 DELETE FROM schema_migrations WHERE version >= 8;",
            )
            .unwrap();
        storage.migrate().unwrap();

        let migrated = storage.load_config().unwrap();
        assert_eq!(migrated.debounce_us, 5000);

        // Custom debounce value (e.g. 1500) should not be overwritten
        storage
            .conn
            .execute_batch(
                "UPDATE config SET debounce_us = 1500 WHERE id = 1;
                 DELETE FROM schema_migrations WHERE version >= 8;",
            )
            .unwrap();
        storage.migrate().unwrap();

        let preserved = storage.load_config().unwrap();
        assert_eq!(preserved.debounce_us, 1500);
    }

    #[test]
    fn test_app_state_round_trip_and_write_guard() {
        let storage = Storage::open_in_memory().expect("open");
        assert_eq!(storage.get_app_state("update.schedule").unwrap(), None);

        storage.set_app_state("update.schedule", "{}").unwrap();
        storage
            .set_app_state("update.schedule", "{\"etag\":\"v1\"}")
            .unwrap();
        assert_eq!(
            storage.get_app_state("update.schedule").unwrap().as_deref(),
            Some("{\"etag\":\"v1\"}"),
            "a second write must replace, not duplicate"
        );

        // P1-3 covers host-side state too: recording an update check is still
        // a storage write.
        storage.set_writes_allowed(false);
        assert!(matches!(
            storage.set_app_state("update.schedule", "{}"),
            Err(StorageError::WritesBlocked)
        ));
        assert!(
            storage.get_app_state("update.schedule").is_ok(),
            "reads stay allowed"
        );
    }

    #[test]
    fn result_animations_round_trip_and_migrate() {
        use opad_model::result_anim::{Trigger, DROP, NONE};

        let storage = Storage::open_in_memory().expect("open");
        let config = storage.load_config().unwrap();
        assert_eq!(config.result_animations, ResultAnimations::default());

        let mut updated = config.clone();
        updated.result_animations.set(Trigger::SS, DROP);
        updated.result_animations.set(Trigger::D, NONE);
        storage.save_config(&updated).unwrap();
        assert_eq!(storage.load_config().unwrap(), updated);

        // A database from before result animations gets the defaults
        storage
            .conn
            .execute_batch(
                "ALTER TABLE config DROP COLUMN result_animations;
                 DELETE FROM schema_migrations WHERE version >= 16;",
            )
            .unwrap();
        storage.migrate().unwrap();
        assert_eq!(
            storage.load_config().unwrap().result_animations,
            ResultAnimations::default()
        );
    }
}
