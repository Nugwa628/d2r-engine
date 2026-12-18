//! ui options store (user orders 2026-11-21 20:30 and 20:42). Rules for adding or changing an option:
//! wiki page `wiki/Technical/Options store and migration guidelines.md`. HOST POLICY throughout.
//!
//! - ONE store in RAM, loaded once at start. Every reader (frame loop, audio, HUD, other lanes) reads the
//!   RAM copy; nothing reads the document at use time (no polling, no file watch). The document is
//!   written by [`Store::save`] (the options window's Apply) and read again only by [`Store::reload`]
//!   (the window's "Reload config" button).
//! - Storage sits behind [`Backend`]: read / write one whole document (one UTF-8 string) by name. The
//!   file backend ([`file::FileBackend`], not on wasm) is the only code that touches `std::fs`; the store,
//!   the migrations and every reader use no files, threads or blocking calls, so a browser local-storage
//!   backend (one string per document) can be added later without touching them.
//! - Precedence: built-in default < document < environment variable given for this run. An env override
//!   is never written; a live change of that option in the window replaces it for the run.
//! - Document: `{"format": "d2rvs-options", "version": N, "options": {"<id>": value, ...}}`. Loading is
//!   tolerant per option: missing = default; unknown id = kept and written back untouched; wrong type or
//!   out of range = that option's default plus one log line; not JSON = defaults in RAM, the broken text
//!   kept under `<name>.broken.json`, one line on screen. Older versions run through the migration chain
//!   ([`STEPS`], version n -> n+1, pure functions on the document); the first save after a migration keeps
//!   the original text once as `<name>.v<N>.backup.json`. A document from a NEWER exe loads what is known,
//!   keeps everything else and is saved with its higher version and all its keys.
//! - The document stores only values that differ from the built-in default (plus unknown keys), so a
//!   default changed in a later version reaches everyone who never changed that option.
//! - Change notification: every effective change bumps a generation; a reader keeps its last generation
//!   and asks [`Store::changes_since`] once per frame (no callbacks into other code).
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

#[cfg(not(target_arch = "wasm32"))]
pub mod audio;
pub mod display;
pub mod file;
pub mod record;
pub mod gameplay;
pub mod migrate; // The one-time move of a program's older settings folders
pub mod online; // The online game settings (character select cog)
pub mod video;
pub mod viewer;

// ---------------------------------------------------------------- storage interface

/// Whole-document storage by name. A document is one UTF-8 string; a write may fail or be refused
/// (size, quota, permissions) and then returns why; no directory listing is needed.
pub trait Backend: Send + Sync {
    /// The document `name`, or `None` when it does not exist.
    fn read(&self, name: &str) -> Result<Option<String>, String>;
    /// Replaces the document `name` (the file backend writes a temporary file, then renames).
    fn write(&mut self, name: &str, text: &str) -> Result<(), String>;
    /// Where documents live, for messages (a folder path, "browser local storage", ...).
    fn describe(&self) -> String;
}

/// In-memory backend (tests; the shape of a browser local-storage backend).
#[derive(Default, Debug, Clone)]
pub struct MemBackend {
    pub docs: HashMap<String, String>,
    /// refuse writes (to test failed writes)
    pub refuse: bool,
}

impl Backend for MemBackend {
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.docs.get(name).cloned())
    }
    fn write(&mut self, name: &str, text: &str) -> Result<(), String> {
        if self.refuse {
            return Err(format!("{name}: write refused"));
        }
        self.docs.insert(name.to_string(), text.to_string());
        Ok(())
    }
    fn describe(&self) -> String {
        "memory".into()
    }
}

// ---------------------------------------------------------------- options

/// Kind and range of an option.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Int { min: i64, max: i64 },
    Bool,
    /// Null means the preference is absent. Both explicit Boolean values are retained on save.
    OptionalBool,
    /// one of a fixed set of stable words (stored as the word, never as an index)
    Word(&'static [&'static str]),
    /// free text of at most `max` characters ("" = not set)
    Text { max: usize },
}

/// One known option: permanent id (the document key), built-in default, optional per-run env override.
#[derive(Clone, Debug)]
pub struct Def {
    pub id: &'static str,
    pub kind: Kind,
    pub default: Value,
    /// environment variable that overrides the option for this run (never written)
    pub env: Option<&'static str>,
}

/// One migration step: document of version `from` -> version `from + 1` (pure function).
#[derive(Clone, Copy)]
pub struct Step {
    pub from: u32,
    pub apply: fn(&mut Map<String, Value>),
}

/// Document format version this exe writes.
pub const CURRENT: u32 = 2;
/// Document format marker.
pub const FORMAT: &str = "d2rvs-options";
/// The options document's name.
pub const DOC: &str = "options.json";

/// The migration chain (ordered by `from`).
pub const STEPS: &[Step] = &[Step { from: 1, apply: v1_to_v2 }];

/// Version 1 (ui 7cda3b3b2, first shipped in zip -47): a flat object
/// `{"music": m, "sound": s, "ui": "...", "version": 1}` in `%LOCALAPPDATA%\D2RVS\settings\options1192.json`.
/// Version 2: `{"format", "version", "options": {...}}`; `sound` -> `audio.sound`, `music` -> `audio.music`.
fn v1_to_v2(doc: &mut Map<String, Value>) {
    let mut opts = Map::new();
    for (old, new) in [("sound", ids::SOUND), ("music", ids::MUSIC)] {
        if let Some(v) = doc.remove(old) {
            opts.insert(new.to_string(), v);
        }
    }
    doc.remove("ui");
    doc.remove("version");
    // any other flat key of a version 1 document is an unknown option: kept
    let rest: Vec<String> = doc.keys().cloned().collect();
    for k in rest {
        if let Some(v) = doc.remove(&k) {
            opts.insert(k, v);
        }
    }
    doc.insert("format".into(), json!(FORMAT));
    doc.insert("options".into(), Value::Object(opts));
}

/// Ids that were used once and must never be used again (rule 4).
pub const RETIRED: &[&str] = &["sound", "music"];

/// Option ids (permanent document keys).
pub mod ids {
    /// Master volume of every sound including music, 0-100 (SOURCE: `soundoptionspanelhd.json` `Sound`
    /// slider, `onUpdateMessage` `OptionsPanelMessage:SetMasterVolume`, tooltip
    /// `@OptionsMenuMasterVolumeTooltip` "Control the volume of all sounds in the game.").
    pub const SOUND: &str = "audio.sound";
    /// Music volume 0-100 (SOURCE: `Music` slider, `@OptionsMenuMusicVolumeTooltip`).
    pub const MUSIC: &str = "audio.music";
}

/// The viewer's options: the one table of built-in defaults (rule 7).
pub fn viewer_defs() -> Vec<Def> {
    vec![
        // defaults 100 / 100 (HYPOTHESIS); env names AUTHORED (test and hold overrides)
        Def { id: ids::SOUND, kind: Kind::Int { min: 0, max: 100 }, default: json!(100), env: Some("D2R_SOUND_VOLUME") },
        Def { id: ids::MUSIC, kind: Kind::Int { min: 0, max: 100 }, default: json!(100), env: Some("D2R_MUSIC_VOLUME") },
    ]
    .into_iter()
    .chain(audio::defs())
    .chain(record::defs())
    .chain(video::defs())
    .chain(display::defs())
    .chain(gameplay::defs())
    .chain(viewer::defs())
    .chain(online::defs())
    .chain([viewer::BESTIARY_DLSS_NR_DEF])
    .collect()
}

/// Where an option's effective value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// the built-in default
    Default,
    /// the options document or a change in the window
    Stored,
    /// this run's environment variable (never written)
    Env,
}

// ---------------------------------------------------------------- the store

pub struct Store {
    backend: Box<dyn Backend>,
    name: String,
    defs: Vec<Def>,
    steps: Vec<Step>,
    current: u32,
    /// known options as held (document values and the window's changes)
    values: Map<String, Value>,
    /// unknown option ids from the document (written back untouched)
    unknown: Map<String, Value>,
    /// unknown top-level document keys (written back untouched)
    extra: Map<String, Value>,
    /// version of the loaded document (a newer one is kept on save)
    loaded_version: u32,
    /// original text of an older document, kept once next to it before the first rewrite
    backup: Option<(String, String)>,
    env: Map<String, Value>,
    counter: u64,
    changed: Vec<(u64, String)>,
    /// one line for the window: the last load / reload / save problem
    pub last_error: Option<String>,
    /// per-option notes of the last load / reload (wrong type, out of range, migrated from version N)
    pub notes: Vec<String>,
    /// The other documents of this storage as held in RAM ([`Store::held_doc`]; None: no document)
    held_docs: HashMap<String, Option<String>>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("doc", &self.name).field("values", &self.values).field("env", &self.env).finish()
    }
}

pub type Shared = Arc<RwLock<Store>>;

/// Editable state at a point in time (the window's Discard returns to it).
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    values: Map<String, Value>,
    env: Map<String, Value>,
}

struct Parsed {
    values: Map<String, Value>,
    unknown: Map<String, Value>,
    extra: Map<String, Value>,
    version: u32,
    /// version found in the document (before migration)
    from: u32,
    notes: Vec<String>,
}

impl Store {
    /// The viewer's store: its options, migration chain and current version.
    pub fn load(backend: Box<dyn Backend>, env: impl Fn(&str) -> Option<String>) -> Store {
        Store::load_with(backend, DOC, viewer_defs(), STEPS.to_vec(), CURRENT, env)
    }

    /// A store over any option table and migration chain (tests use their own).
    pub fn load_with(backend: Box<dyn Backend>, name: &str, defs: Vec<Def>, steps: Vec<Step>, current: u32, env: impl Fn(&str) -> Option<String>) -> Store {
        let mut s = Store {
            backend,
            name: name.to_string(),
            defs,
            steps,
            current,
            values: Map::new(),
            unknown: Map::new(),
            extra: Map::new(),
            loaded_version: current,
            backup: None,
            env: Map::new(),
            counter: 0,
            changed: Vec::new(),
            last_error: None,
            notes: Vec::new(),
            held_docs: HashMap::new(),
        };
        match s.backend.read(name) {
            Ok(None) => {}
            Ok(Some(text)) => match s.parse(&text) {
                Ok(p) => {
                    if p.from < s.current {
                        s.backup = Some((format!("{}.v{}.backup.json", stem(name), p.from), text));
                    }
                    s.take(p);
                }
                Err(e) => {
                    let keep = format!("{}.broken.json", stem(name));
                    let kept = s.backend.write(&keep, &text).map(|_| keep).unwrap_or_else(|w| format!("not kept: {w}"));
                    s.last_error = Some(format!("{name} is not readable ({e}); defaults in use, the text is kept as {kept}"));
                }
            },
            Err(e) => s.last_error = Some(format!("{name}: {e}; defaults in use")),
        }
        for d in &s.defs {
            // an empty variable counts as not set (as the recorder always read them)
            if let Some(raw) = d.env.and_then(|k| env(k)).filter(|r| !r.trim().is_empty()) {
                match parse_env(d.id, d.kind, &raw) {
                    Some(v) => {
                        s.env.insert(d.id.to_string(), v);
                    }
                    None => s.notes.push(format!("{}={raw:?} is not a valid {} value: ignored", d.env.unwrap_or(""), d.id)),
                }
            }
        }
        for n in &s.notes {
            eprintln!("906 options1192 {n}");
        }
        s
    }

    pub fn describe(&self) -> String {
        format!("{} in {}", self.name, self.backend.describe())
    }

    /// Another whole document in the same storage (the key bindings until they join the options
    /// document), as the storage holds it now. Windows read [`Store::held_doc`] instead.
    pub fn read_doc(&self, name: &str) -> Result<Option<String>, String> {
        self.backend.read(name)
    }

    /// Replaces another document: in RAM first (every window over this store reads it from there, even when the
    /// write fails, like the options values), then in the storage.
    pub fn write_doc(&mut self, name: &str, text: &str) -> Result<(), String> {
        self.held_docs.insert(name.to_string(), Some(text.to_string()));
        self.backend.write(name, text)
    }

    /// Another document as this store holds it: the text of its last [`Store::write_doc`] or
    /// [`Store::reload_doc`], else read once from the storage (at the first window's start). Every options window
    /// over one store reads one copy, so a window never writes back an older copy than another window applied. An
    /// unreadable document is not held: the next call reads again.
    pub fn held_doc(&mut self, name: &str) -> Result<Option<String>, String> {
        if let Some(text) = self.held_docs.get(name) {
            return Ok(text.clone());
        }
        let text = self.backend.read(name)?;
        self.held_docs.insert(name.to_string(), text.clone());
        Ok(text)
    }

    /// Reload config of another document: the storage's text into RAM ([`Store::held_doc`]). An unreadable
    /// document keeps the held text and returns why.
    pub fn reload_doc(&mut self, name: &str) -> Result<Option<String>, String> {
        let text = self.backend.read(name)?;
        self.held_docs.insert(name.to_string(), text.clone());
        Ok(text)
    }

    /// The viewer's store over memory only (nothing read or written: tests, previews).
    pub fn memory() -> Store {
        Store::load(Box::new(MemBackend::default()), |_| None)
    }

    pub fn def(&self, id: &str) -> Option<&Def> {
        self.defs.iter().find(|d| d.id == id)
    }

    /// Effective value: env override, else the held value, else the built-in default.
    pub fn get(&self, id: &str) -> Value {
        if id == video::ids::GRAPHICS_PRESET && self.def(id).is_some() {
            if self.values.get(id).and_then(Value::as_str) == Some("custom") {
                return Value::from("custom");
            }
            return Value::from(video::detect_graphics_preset(self));
        }
        let Some(d) = self.def(id) else { return self.unknown.get(id).cloned().unwrap_or(Value::Null) };
        self.env.get(id).or_else(|| self.values.get(id)).cloned().unwrap_or_else(|| d.default.clone())
    }

    pub fn get_i64(&self, id: &str) -> i64 {
        self.get(id).as_i64().unwrap_or(0)
    }

    pub fn get_bool(&self, id: &str) -> bool {
        self.get(id).as_bool().unwrap_or(false)
    }

    /// True when this run's environment overrides `id`.
    pub fn is_env_override(&self, id: &str) -> bool {
        self.env.contains_key(id)
    }

    /// Where the effective value of `id` comes from.
    pub fn source(&self, id: &str) -> Source {
        if self.env.contains_key(id) {
            Source::Env
        } else if self.values.contains_key(id) {
            Source::Stored
        } else {
            Source::Default
        }
    }

    /// Sets a known option in RAM (live for every reader; the document is written only by
    /// [`Store::save`]). Invalid values are refused. Returns true when the effective value changed.
    pub fn set(&mut self, id: &str, v: Value) -> bool {
        let Some(d) = self.def(id).cloned() else { return false };
        let Some(v) = check(d.kind, &v) else { return false };
        if id == video::ids::GRAPHICS_PRESET {
            let old_preset = self.get(id);
            let mut changed = false;
            if let Some(entries) = v.as_str().and_then(video::graphics_preset_values) {
                for (row_id, row_val) in entries {
                    let row_old = self.get(row_id);
                    self.env.remove(row_id);
                    self.values.insert(row_id.to_string(), Value::from(row_val));
                    if self.note_if_changed(row_id, &row_old) {
                        changed = true;
                    }
                }
                self.env.remove(id);
                self.values.remove(id);
            } else {
                self.env.remove(id);
                self.values.insert(id.to_string(), v);
            }
            return self.note_if_changed(id, &old_preset) || changed;
        }
        let old_preset = video::GRAPHICS_PRESET_ROWS.contains(&id).then(|| self.get(video::ids::GRAPHICS_PRESET));
        let old = self.get(id);
        self.env.remove(id);
        self.values.insert(id.to_string(), v);
        let changed = self.note_if_changed(id, &old);
        if let Some(old_preset) = old_preset {
            self.values.remove(video::ids::GRAPHICS_PRESET);
            self.note_if_changed(video::ids::GRAPHICS_PRESET, &old_preset);
        }
        changed
    }

    /// Back to the built-in default (in RAM).
    pub fn set_default(&mut self, id: &str) -> bool {
        let Some(d) = self.def(id).cloned() else { return false };
        self.set(id, d.default)
    }

    /// Writes the document: values that differ from their default, unknown ids and unknown top-level
    /// keys; env overrides are not written. An older document is kept once as a backup first. A failed
    /// write keeps the RAM values and sets `last_error`.
    pub fn save(&mut self) -> Result<(), String> {
        let r = self.save_inner();
        self.last_error = r.as_ref().err().cloned();
        r
    }

    /// Persist a single setting without saving other pending edits in RAM.
    pub(crate) fn save_option(&mut self, id: &str, value: Value) -> Result<(), String> {
        let r = self.save_option_inner(id, value);
        self.last_error = r.as_ref().err().cloned();
        r
    }

    fn save_option_inner(&mut self, id: &str, value: Value) -> Result<(), String> {
        let d = self.def(id).ok_or_else(|| format!("Unknown option {id}"))?;
        let v = check(d.kind, &value).ok_or_else(|| format!("Invalid value for {id}"))?;
        let mut persist = self.backend.read(&self.name)?.map(|text| self.parse(&text).map(|p| (p, text))).transpose()?;
        let mut opts = Map::new();
        let mut extra = Map::new();
        let mut version = self.current;
        if let Some((parsed, _)) = persist.as_mut() {
            opts.append(&mut parsed.unknown);
            opts.append(&mut parsed.values);
            extra.append(&mut parsed.extra);
            version = parsed.version;
        }
        if v == d.default {
            opts.remove(id);
        } else {
            opts.insert(id.to_owned(), v.clone());
        }
        if let Some((parsed, text)) = persist.filter(|(p, _)| p.from < self.current) {
            let backup = format!("{}.v{}.backup.json", stem(&self.name), parsed.from);
            if self.backend.read(&backup)?.is_none() {
                self.backend.write(&backup, &text)?;
            }
        }
        self.write_document(opts, extra, version)?;
        self.set(id, v);
        Ok(())
    }

    fn save_inner(&mut self) -> Result<(), String> {
        if let Some((name, text)) = self.backup.clone() {
            if self.backend.read(&name)?.is_none() {
                self.backend.write(&name, &text)?;
            }
            self.backup = None;
        }
        let mut opts = self.unknown.clone();
        for d in &self.defs {
            if let Some(v) = self.values.get(d.id).filter(|v| **v != d.default) {
                opts.insert(d.id.to_string(), v.clone());
            }
        }
        self.write_document(opts, self.extra.clone(), self.loaded_version)
    }

    fn write_document(&mut self, opts: Map<String, Value>, mut doc: Map<String, Value>, version: u32) -> Result<(), String> {
        doc.insert("format".into(), json!(FORMAT));
        doc.insert("version".into(), json!(version.max(self.current)));
        doc.insert("options".into(), Value::Object(opts));
        let mut text = serde_json::to_string_pretty(&Value::Object(doc)).map_err(|e| e.to_string())?;
        text.push('\n');
        self.backend.write(&self.name, &text)
    }

    /// "Reload config": reads the document again into RAM (the only document -> RAM path after start).
    /// A missing document means defaults; an unreadable one keeps the RAM values and returns why. Env
    /// overrides stay.
    pub fn reload(&mut self) -> Result<(), String> {
        let parsed = match self.backend.read(&self.name) {
            Ok(None) => Ok(Parsed { values: Map::new(), unknown: Map::new(), extra: Map::new(), version: self.current, from: self.current, notes: Vec::new() }),
            Ok(Some(text)) => self.parse(&text).map(|p| {
                if p.from < self.current {
                    self.backup = Some((format!("{}.v{}.backup.json", stem(&self.name), p.from), text.clone()));
                }
                p
            }),
            Err(e) => Err(e),
        };
        match parsed {
            Ok(p) => {
                let ids: Vec<&'static str> = self.defs.iter().map(|d| d.id).collect();
                let old: Vec<Value> = ids.iter().map(|id| self.get(id)).collect();
                self.take(p);
                for (id, o) in ids.iter().zip(old) {
                    self.note_if_changed(id, &o);
                }
                self.last_error = None;
                Ok(())
            }
            Err(e) => {
                let e = format!("{} not reloaded ({e}); the values in use are kept", self.name);
                self.last_error = Some(e.clone());
                Err(e)
            }
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot { values: self.values.clone(), env: self.env.clone() }
    }

    /// Back to a snapshot (the window's Discard); notes every option whose value changes.
    pub fn restore(&mut self, s: &Snapshot) {
        let ids: Vec<&'static str> = self.defs.iter().map(|d| d.id).collect();
        let old: Vec<Value> = ids.iter().map(|id| self.get(id)).collect();
        self.values = s.values.clone();
        self.env = s.env.clone();
        for (id, o) in ids.iter().zip(old) {
            self.note_if_changed(id, &o);
        }
    }

    /// Current generation (bumped by every effective change).
    pub fn generation(&self) -> u64 {
        self.counter
    }

    /// Ids changed after generation `*seen`; moves `*seen` to now. Call once per frame.
    pub fn changes_since(&self, seen: &mut u64) -> Vec<String> {
        let out = self.changed.iter().filter(|(g, _)| *g > *seen).map(|(_, id)| id.clone()).collect();
        *seen = self.counter;
        out
    }

    fn note_if_changed(&mut self, id: &str, old: &Value) -> bool {
        if self.get(id) == *old {
            return false;
        }
        self.counter += 1;
        self.changed.retain(|(_, i)| i != id);
        self.changed.push((self.counter, id.to_string()));
        true
    }

    fn take(&mut self, p: Parsed) {
        self.values = p.values;
        self.unknown = p.unknown;
        self.extra = p.extra;
        self.loaded_version = p.version;
        self.notes = p.notes;
    }

    /// JSON text -> current-version values (migrated, checked per option).
    fn parse(&self, text: &str) -> Result<Parsed, String> {
        let v: Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text)).map_err(|e| e.to_string())?;
        let Value::Object(mut doc) = v else { return Err("not a JSON object".into()) };
        let mut notes = Vec::new();
        // a document without "options" is the flat version 1
        let mut version = match (doc.get("options").is_some_and(Value::is_object), doc.get("version").and_then(Value::as_u64)) {
            (true, Some(n)) => n as u32,
            (true, None) => self.current,
            (false, _) => 1,
        };
        let found = version;
        while version < self.current {
            match self.steps.iter().find(|s| s.from == version) {
                Some(s) => {
                    (s.apply)(&mut doc);
                    version += 1;
                }
                None => {
                    notes.push(format!("no migration from version {version}: options read as they are"));
                    break;
                }
            }
        }
        if found < self.current {
            notes.push(format!("{} migrated from version {found} to {}", self.name, self.current));
        }
        let Some(Value::Object(opts)) = doc.remove("options") else { return Err("no options object".into()) };
        doc.remove("format");
        doc.remove("version");
        let (mut values, mut unknown) = (Map::new(), Map::new());
        for (k, v) in opts {
            match self.def(&k) {
                Some(d) => match check(d.kind, &v) {
                    Some(v) => {
                        values.insert(k, v);
                    }
                    None => notes.push(format!("option {k} = {v} is not valid: default {} in use", d.default)),
                },
                None => {
                    unknown.insert(k, v);
                }
            }
        }
        Ok(Parsed { values, unknown, extra: doc, version: found.max(self.current), from: found, notes })
    }
}

fn stem(name: &str) -> &str {
    name.strip_suffix(".json").unwrap_or(name)
}

/// A value that fits the kind exactly (no clamping: out of range = invalid = default).
fn check(kind: Kind, v: &Value) -> Option<Value> {
    match kind {
        Kind::Int { min, max } => v.as_i64().filter(|i| (min..=max).contains(i)).map(Value::from),
        Kind::Bool => v.as_bool().map(Value::from),
        Kind::OptionalBool => if v.is_null() { Some(Value::Null) } else { v.as_bool().map(Value::from) },
        Kind::Word(words) => v.as_str().filter(|s| words.contains(s)).map(Value::from),
        Kind::Text { max } => v.as_str().filter(|s| s.chars().count() <= max).map(Value::from),
    }
}

fn parse_env(id: &str, kind: Kind, raw: &str) -> Option<Value> {
    let t = raw.trim();
    let v = match kind {
        // OP8: D2R_PLAYERS is clamped to 1..8 like the game's /players (contract); other numbers out of range are refused
        Kind::Int { min, max } if id == gameplay::ids::OFFLINE_DIFFICULTY_SCALING => t.parse::<i64>().ok().map(|i| Value::from(i.clamp(min, max))),
        Kind::Int { .. } => t.parse::<i64>().ok().map(Value::from),
        Kind::Bool if id == display::ids::LEGACY_WIDESCREEN => display::parse_legacy_aspect_env(t).map(Value::Bool),
        Kind::Bool if video::bool_alias(id, t).or(viewer::bool_alias(id, t)).is_some() => video::bool_alias(id, t).or(viewer::bool_alias(id, t)).map(Value::Bool),
        Kind::Bool | Kind::OptionalBool => match t.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => Some(Value::Bool(true)),
            "0" | "false" | "off" | "no" => Some(Value::Bool(false)),
            _ => None,
        },
        Kind::Word(words) => {
            let l = t.to_ascii_lowercase();
            let w = words.iter().find(|w| **w == l).copied().or_else(|| audio::alias(id, &l)).or_else(|| video::alias(id, &l).or_else(|| viewer::alias(id, &l)).or_else(|| gameplay::alias(id, &l)).or_else(|| record::alias(&l)).filter(|a| words.contains(a)));
            Some(Value::from(w.unwrap_or(t)))
        }
        Kind::Text { .. } => Some(Value::from(t)),
    }?;
    check(kind, &v)
}

// ---------------------------------------------------------------- process-wide store

static GLOBAL: OnceLock<Shared> = OnceLock::new();

/// Installs the viewer's store for every reader in the process (first call wins; false after).
pub fn install(s: Shared) -> bool {
    GLOBAL.set(s).is_ok()
}

/// The installed store, if the viewer installed one.
pub fn global() -> Option<&'static Shared> {
    GLOBAL.get()
}

/// Effective value of `id` from the installed store (None without a store).
pub fn get_i64(id: &str) -> Option<i64> {
    global().and_then(|s| s.read().ok().map(|s| s.get_i64(id)))
}

pub fn get_bool(id: &str) -> Option<bool> {
    global().and_then(|s| s.read().ok().map(|s| s.get_bool(id)))
}

#[cfg(test)]
mod tests;
