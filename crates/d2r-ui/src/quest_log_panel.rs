//! The Quest Log panel, drawn from its installed HD layouts and shared by the offline host and the live client.
//! It offers navigation (act tabs, quest selection, close) and decodes the confirmed quest record. With confirmed
//! progress ([`progress`]) it draws the selected quest's description page, counts and the Tal Rasha symbol; icon
//! frames and overlays stay unknown.
//!
//! SOURCE (installed `data/global/ui/layouts`, host 3.3.93847, through [`Assets::layout`] and `_profilehd.json`):
//! - `questlogpaneloriginalhd.json`, root `QuestLogPanel` `QuestLogPanelOriginal`: `anchor` `$LeftPanelAnchor`, `rect`
//!   `$LeftPanelRect`, `gridColumnPositions` [190, 497, 805], `gridRowPositions` [312, 617].
//! - children in drawing order: `Background` (`PANEL\Quest_Log\QuestLog_BG`), `LeftHinge`, `ClickCatcher`, `Title`
//!   (`@minipanelquest`, `$StyleTitleBlock`), the `TabBarWidget` `Tabs` ((75, 148), 4 tabs of 253 x 70, padding 1,
//!   `PANEL\Quest_Log\QuestLogTab_Classic`, inactive frame 1, active frame 0, labels I..IV, `$MediumLargeFontSize`,
//!   `$TabsActiveTextColorInGame` / `$TabsInactiveTextColor`, `QuestLogPanelMessage:SelectTab`), the pages `Tab0` ..
//!   `Tab3` of `QuestLogButtonWidget`s `QuestN` (`gridPosition`, icon `QuestIcons\aXqY`), `Quest11`'s child
//!   `TalRashaSymbol` ((-322, 458), `PANEL\Quest_Log\TalRashaSymbol`, 7 frames), `Tab3`'s unnamed `QLPanelCover` at
//!   (82, 528), `ShortDescription` ((279, 890) width 600, centred, `$XMediumLargeFontSize`, `$DescriptionTitleColor`),
//!   `LongDescription` ((220, 1012) 720 x 250, Formal, `lineWrap`), `Cancel` (`PANEL\closebtn_4x` at (1075, 9),
//!   hovered frame 3, `@strClose`, `cursor_close_window_hd`, `QuestLogPanelMessage:Close`), `Speech`
//!   (`PANEL\Quest_Log\QuestLogDialogueButton` at (373, 1282), `@playQuestDialogue`, `$StyleFEButtonText`,
//!   `QuestLogPanelMessage:PlayDialogue`) and the templates `TemplateGem`, `TemplateSocket`, `TemplateQuestComplete`.
//! - `questlogpanelexpansionhd.json` is `basedOn` the original. It changes `Tabs` (`PANEL\Quest_Log\QuestLogTab`,
//!   5 tabs of 205 x 70, padding -2, labels I..V) and adds `Tab4` (`Quest21` .. `Quest26`, icons `a5q1` .. `a5q6`).
//! - The widget number `N` of `QuestN` is the quest's place in the act in quest-table order; the icon file follows the
//!   place on the page. Example: `Quest3` (The Search for Cain) uses `a1q3`, `Quest2` (Tools of the Trade) uses `a1q5`.
//! - `quests.json` names the quests `qstsa{act}q{n}`, `n` in quest-table order (`qstsa1q4` "The Search for Cain").
//!
//! Legacy code reconstruction (D2MOO 2eef3a65; D2R parity is a HYPOTHESIS):
//! - The quest record is 96 bytes, 16 flag bits per quest; flag `f` of quest `q` is bit `16 q + f`, byte `bit >> 3`,
//!   mask `1 << (bit & 7)` (`QUESTRECORD_GetQuestState`, `BITMANIP_GetBitState`, `gdwBitMasks`).
//! - Server message 0x28: unit type, unit GUID (u32), terminate type, 96 record bytes (`QUESTRECORD_CopyRecordToBuffer`
//!   copies the record unchanged). Unit type 6 carries the player's record for the current difficulty. Message 0x29
//!   carries 96 bytes of game quest flags.
//! - Flags: see [`QuestFlag`]. Quest record indices: act I 1..6, II 9..14, III 17..22, IV 25..27, V 35..40. Quest ids
//!   (`D2Quests`): act I 1..6, II 8..13, III 15..20, IV 22..24, V 31..36, in the same order.
//! - Quest log status: at join the server sends message 0x52 with one status byte per quest record index (41), and
//!   message 0x5D (quest id, flags, status, count) when a status changes (`QUESTS_StatusCallback`,
//!   `QUESTS_StatusCyclerEx`). The status is the quest's server state `fLastState`, filtered per quest
//!   (`pfStatusFilter`, `QUESTS_RefreshStatus`); it is not derivable from the record alone. The count of 0x5D is the
//!   Den of Evil monsters left (record index 1) or the soldiers left to rescue (36).
//! - Message 0x50 carries quest-specific values: quest id 1 the Den of Evil monsters left, the Tal Rasha tomb level
//!   offset and the soldiers left; 2 the hireling; 4 the Cairn Stone order (5 values); 13 the tomb level offset.
//! - Which installed `quests.json` progress line (`qstsa1q11` .. `qstsa1q15`, `qstsa5q22` "Rescue %d more Soldiers
//!   ..", ...) a status selects is client logic, not in D2MOO. Its source is a legacy reconstruction of the classic
//!   client (diablo2-web); see [`progress`] for the rule, the tables and what stays UNRESOLVED.
//!
//! STATIC / HYPOTHESIS:
//! - Child rects are relative to their parent; a quest button's `gridPosition` picks its top-left corner from the grid
//!   lists (STATIC: the columns leave 190 / 186 units of margin in the 1162-unit panel; centre points would not).
//! - The `basedOn` merge is [`crate::inventory_layout::merged`]. It repeats an unnamed child that both files list;
//!   identical repeated images are drawn once.
//! - Tabs are laid out left to right from the bar rect with `tabSize` + `tabPadding`; labels are centred.
//! - A text box without a height is top-aligned.
//! - The original layout is used for a classic character, the expansion layout for an expansion character.
//! - Every quest can be selected; the selection shows the quest name. The panel keeps its tab and selection while
//!   closed.
//! - Quest icons are drawn with [`STATIC_ICON_FRAME`] unless the product passes a confirmed frame. This is a fixed
//!   frame, not a statement about quest progress.
//!
//! - `TalRashaSymbol` has 7 frames and message 0x50 carries a tomb level offset from the first of the 7 tombs. The
//!   classic reconstruction draws its symbol with that offset as frame on the True Tomb page
//!   ([`progress::tomb_symbol_frame`]); the panel does so at the button position + the child position (HYPOTHESIS
//!   for D2R).
//! - The long description is wrapped greedily at the output size into lines of the face height ([`crate::ui::Ui::line_h`], STATIC), top-aligned (HYPOTHESIS, as the
//!   options page; `lineWrap` is set).
//!
//! UNRESOLVED: the meaning of the 27 frames of each quest icon; when the completion overlay, the gem and the gold
//! socket templates are drawn; the stone and rune pictures some description lines introduce; the opening tab; whether unreached acts or unstarted quests can be selected; the
//! selection highlight (panels: now `crate::quest_select`, measured in a capture); when `Speech` is shown; the controller layouts.
use std::collections::HashMap;

use serde_json::Value;

use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::jsonc::{self, LRect, Profile};
use crate::style::{button_text, style_of};
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Frames, Ui, id};

pub const ORIGINAL: &str = "questlogpaneloriginalhd.json";
pub const EXPANSION: &str = "questlogpanelexpansionhd.json";
pub const QUESTS_STRINGS: &str = "data/local/lng/strings/quests.json";
/// The string column the shared assets use for every other table.
pub const DEFAULT_LANGUAGE: &str = "enUS";
pub const SELECT_TAB_MESSAGE: &str = "QuestLogPanelMessage:SelectTab";
/// The child image name of `Quest11`.
pub const TAL_RASHA_SYMBOL: &str = "TalRashaSymbol";
pub const CLOSE_MESSAGE: &str = "QuestLogPanelMessage:Close";
pub const PLAY_DIALOGUE_MESSAGE: &str = "QuestLogPanelMessage:PlayDialogue";
/// Quest record size in bytes (legacy code reconstruction).
pub const QUEST_RECORD_BYTES: usize = 96;
/// Unit type of server message 0x28 that carries the player's own record (legacy code reconstruction).
pub const PLAYER_RECORD_UNIT_TYPE: u8 = 6;
/// Status bytes of server message 0x52 (`MAX_QUEST_STATUS`, legacy code reconstruction).
pub const QUEST_STATUS_COUNT: usize = 41;
/// Quest buttons in the expansion layout (`Quest0` .. `Quest26`).
pub const LOG_QUESTS: u8 = 27;
/// The icon frame drawn when the product gives none (HYPOTHESIS: a fixed frame, module note).
pub const STATIC_ICON_FRAME: u32 = 0;

/// The icon frame of a completed quest: the grey end of the 25-step gold-to-grey fade (frames 17..24 are identical;
/// measured from a capture by panels, `crate::quest_select`). Completed quests were observed
/// to use the grey icon.
pub const COMPLETED_ICON_FRAME: u32 = 24;

/// Show localized quest-title hover tooltip over each Quest Log icon (`D2R_QUEST_LOG_POLISH=0` off).
pub fn quest_log_polish_on() -> bool {
    std::env::var("D2R_QUEST_LOG_POLISH").map_or(true, |v| v.trim() != "0")
}

/// [`COMPLETED_ICON_FRAME`] when the confirmed player record (0x28) has the quest's `RewardGranted` bit (bit 0, the
/// classic "completed" bit A of [`progress`]); None otherwise or without a confirmed record.
pub fn completed_icon_frame(progress: Option<&progress::QuestProgress<'_>>, record: u8) -> Option<u32> {
    progress?.player.flag(record, QuestFlag::RewardGranted)?.then_some(COMPLETED_ICON_FRAME)
}

/// First log index, quest count, first quest record index and first quest id of each act (SOURCE layouts; legacy
/// code reconstruction for the record indices and quest ids).
const ACTS: [(u8, u8, u8, u8); 5] = [(0, 6, 1, 1), (6, 6, 9, 8), (12, 6, 17, 15), (18, 3, 25, 22), (21, 6, 35, 31)];

/// The quest record index of a quest id (`D2Quests`) shown in the log; `None` for the gossip and unused ids.
pub fn record_of_quest_id(quest_id: u8) -> Option<u8> {
    ACTS.iter().find_map(|&(_, count, record, first_id)| (quest_id >= first_id && quest_id < first_id + count).then(|| record + quest_id - first_id))
}

/// Which installed layout is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Original,
    Expansion,
}

impl Variant {
    pub fn file(self) -> &'static str {
        match self {
            Variant::Original => ORIGINAL,
            Variant::Expansion => EXPANSION,
        }
    }
}

/// One quest of the log, from its widget number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogQuest {
    /// `N` of `QuestN`
    pub log_index: u8,
    /// 1..=5
    pub act: u8,
    /// 1-based place in the act in quest-table order
    pub number: u8,
    /// quest record index (`QUESTSTATEFLAG_A{act}Q{number}`)
    pub record: u8,
}

impl LogQuest {
    pub fn from_log_index(log_index: u8) -> Option<Self> {
        ACTS.iter().enumerate().find_map(|(a, &(first, count, record, _))| {
            (log_index >= first && log_index < first + count).then(|| LogQuest {
                log_index,
                act: a as u8 + 1,
                number: log_index - first + 1,
                record: record + log_index - first,
            })
        })
    }

    /// `quests.json` key of the quest name.
    pub fn name_key(&self) -> String {
        format!("qstsa{}q{}", self.act, self.number)
    }
}

/// The 16 flags of one quest (legacy code reconstruction, `D2C_OriginalQuestFlags`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestFlag {
    RewardGranted = 0,
    RewardPending = 1,
    Started = 2,
    LeaveTown = 3,
    EnterArea = 4,
    Custom1 = 5,
    Custom2 = 6,
    Custom3 = 7,
    Custom4 = 8,
    Custom5 = 9,
    Custom6 = 10,
    Custom7 = 11,
    UpdateQuestLog = 12,
    PrimaryGoalDone = 13,
    CompletedNow = 14,
    CompletedBefore = 15,
}

/// A 96-byte quest record exactly as the server sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestRecord {
    pub bytes: [u8; QUEST_RECORD_BYTES],
}

impl QuestRecord {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Some(QuestRecord { bytes: bytes.try_into().ok()? })
    }

    /// The 16 flag bits of quest record index `quest` (bit `f` = flag `f`); `None` past the record.
    pub fn word(&self, quest: u8) -> Option<u16> {
        let i = usize::from(quest) * 2;
        Some(u16::from_le_bytes([*self.bytes.get(i)?, *self.bytes.get(i + 1)?]))
    }

    pub fn flag(&self, quest: u8, flag: QuestFlag) -> Option<bool> {
        Some(self.word(quest)? & (1 << flag as u16) != 0)
    }
}

/// Server message 0x28 after its id byte (legacy code reconstruction).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestInfoMessage {
    pub unit_type: u8,
    pub unit_guid: u32,
    pub terminate_type: u8,
    pub record: QuestRecord,
}

impl QuestInfoMessage {
    /// `payload` = the 102 bytes after the message id.
    pub fn parse(payload: &[u8]) -> Option<Self> {
        if payload.len() != 6 + QUEST_RECORD_BYTES {
            return None;
        }
        Some(QuestInfoMessage {
            unit_type: payload[0],
            unit_guid: u32::from_le_bytes(payload[1..5].try_into().ok()?),
            terminate_type: payload[5],
            record: QuestRecord::from_bytes(&payload[6..])?,
        })
    }

    /// The player's own record (unit type 6), else `None`.
    pub fn player_record(&self) -> Option<&QuestRecord> {
        (self.unit_type == PLAYER_RECORD_UNIT_TYPE).then_some(&self.record)
    }
}

/// Server message 0x52 after its id: the quest log status of every quest record index (legacy code reconstruction).
/// The values are per-quest server states; their text is UNRESOLVED (module note).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestStatusList {
    pub status: [u8; QUEST_STATUS_COUNT],
}

impl QuestStatusList {
    pub fn parse(payload: &[u8]) -> Option<Self> {
        Some(QuestStatusList { status: payload.try_into().ok()? })
    }

    pub fn get(&self, record: u8) -> Option<u8> {
        self.status.get(usize::from(record)).copied()
    }

    /// Applies a 0x5D update of a quest shown in the log; `false` if its quest id has no record index here.
    pub fn apply(&mut self, update: &QuestStatusUpdate) -> bool {
        match update.record().and_then(|r| self.status.get_mut(usize::from(r))) {
            Some(s) => {
                *s = update.status;
                true
            }
            None => false,
        }
    }
}

/// Server message 0x5D after its id (legacy code reconstruction).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestStatusUpdate {
    /// `D2Quests` id
    pub quest_id: u8,
    /// low byte of the server quest's flags
    pub flags: u8,
    pub status: u8,
    /// Den of Evil monsters left or soldiers left to rescue; 0 for the other quests
    pub count: u16,
}

impl QuestStatusUpdate {
    /// `payload` = the 5 bytes after the message id.
    pub fn parse(payload: &[u8]) -> Option<Self> {
        let &[quest_id, flags, status, c0, c1] = payload else { return None };
        Some(QuestStatusUpdate { quest_id, flags, status, count: u16::from_le_bytes([c0, c1]) })
    }

    pub fn record(&self) -> Option<u8> {
        record_of_quest_id(self.quest_id)
    }
}

/// Server message 0x50 after its id: quest-specific values (legacy code reconstruction, `D2GSPacketSrv50`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestProgressMessage {
    /// quest id 1: values of three quests at once
    Counts { monsters_left: u16, tomb_level_offset: u16, soldiers_left: u16 },
    /// quest id 2
    Hireling(u16),
    /// quest id 4: the Cairn Stone order, each 0..=4
    StoneOrder([u16; 5]),
    /// quest id 13: tomb level offset from the first Tal Rasha tomb
    TombLevelOffset(u16),
    Other { quest_id: u16, bytes: [u8; 12] },
}

impl QuestProgressMessage {
    /// `payload` = the 14 bytes after the message id.
    pub fn parse(payload: &[u8]) -> Option<Self> {
        if payload.len() != 14 {
            return None;
        }
        let w = |i: usize| u16::from_le_bytes([payload[2 + 2 * i], payload[3 + 2 * i]]);
        Some(match u16::from_le_bytes([payload[0], payload[1]]) {
            1 => QuestProgressMessage::Counts { monsters_left: w(0), tomb_level_offset: w(1), soldiers_left: w(2) },
            2 => QuestProgressMessage::Hireling(w(0)),
            4 => QuestProgressMessage::StoneOrder([w(0), w(1), w(2), w(3), w(4)]),
            13 => QuestProgressMessage::TombLevelOffset(w(0)),
            quest_id => QuestProgressMessage::Other { quest_id, bytes: payload[2..].try_into().ok()? },
        })
    }
}

/// An `ImageWidget` of the layout.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub name: Option<String>,
    pub file: String,
    /// relative to the parent widget
    pub at: [f32; 2],
    pub frame: u32,
}

/// A `TextBoxWidget` of the layout.
#[derive(Clone, Debug)]
pub struct TextBox {
    pub rect: LRect,
    pub text: Option<String>,
    pub style: Style,
}

/// A `ButtonWidget` of the layout.
#[derive(Clone, Debug)]
pub struct Button {
    pub at: [f32; 2],
    pub file: String,
    pub frames: Frames,
    pub label: Option<String>,
    pub label_style: Style,
    pub tooltip: Option<String>,
    pub sound: Option<String>,
    pub message: Option<String>,
    pub fields: Value,
}

/// The `TabBarWidget`.
#[derive(Clone, Debug)]
pub struct TabBar {
    pub at: [f32; 2],
    pub file: String,
    pub size: [f32; 2],
    pub padding: [f32; 2],
    pub active_frames: Vec<u32>,
    pub inactive_frames: Vec<u32>,
    pub labels: Vec<String>,
    pub style: Style,
    pub active_color: [f32; 4],
    pub inactive_color: [f32; 4],
    pub message: Option<String>,
}

impl TabBar {
    pub fn count(&self) -> usize {
        self.labels.len()
    }

    /// Tab `i` relative to the panel (HYPOTHESIS: left to right, module note).
    pub fn rect(&self, i: usize) -> LRect {
        LRect { x: self.at[0] + i as f32 * (self.size[0] + self.padding[0]), y: self.at[1], w: self.size[0], h: self.size[1] }
    }
}

/// A `QuestLogButtonWidget`.
#[derive(Clone, Debug)]
pub struct QuestButton {
    pub quest: LogQuest,
    pub grid: [usize; 2],
    /// top-left relative to the panel
    pub at: [f32; 2],
    pub icon: String,
    /// child images (`TalRashaSymbol`), relative to the button; drawn with [`progress::QuestProgress::tomb_symbol_frame`]
    pub children: Vec<Image>,
}

/// One `TabN` page.
#[derive(Clone, Debug, Default)]
pub struct QuestPage {
    pub buttons: Vec<QuestButton>,
    /// page images drawn under the buttons' layer order (`QLPanelCover`), relative to the panel
    pub images: Vec<Image>,
}

/// The installed panel of one variant.
#[derive(Clone, Debug)]
pub struct QuestLogLayout {
    pub variant: Variant,
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub grid_columns: Vec<f32>,
    pub grid_rows: Vec<f32>,
    pub background: Option<Image>,
    pub left_hinge: Option<Image>,
    pub click_catcher: LRect,
    pub title: Option<TextBox>,
    pub tabs: TabBar,
    pub pages: Vec<QuestPage>,
    pub short_description: TextBox,
    pub long_description: TextBox,
    pub cancel: Option<Button>,
    pub speech: Option<Button>,
    pub template_gem: Option<Image>,
    pub template_socket: Option<Image>,
    pub template_quest_complete: Option<Image>,
}

fn image(name: Option<&str>, f: &Value) -> Option<Image> {
    let file = f.get("filename").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    let r = jsonc::rect_of(f.get("rect"));
    Some(Image { name: name.map(str::to_string), file: file.to_string(), at: [r.x, r.y], frame: jsonc::num(f.get("frame")).unwrap_or(0.) as u32 })
}

fn text_box(f: &Value) -> TextBox {
    TextBox {
        rect: jsonc::rect_of(f.get("rect")),
        text: f.get("text").and_then(Value::as_str).map(str::to_string),
        style: style_of(f.get("style").filter(|s| s.is_object()).unwrap_or(&Value::Null)),
    }
}

fn button(f: &Value) -> Option<Button> {
    let file = f.get("filename").and_then(Value::as_str)?.to_string();
    let r = jsonc::rect_of(f.get("rect"));
    let d = Frames::default();
    let frame = |k: &str, v: u32| jsonc::num(f.get(k)).map_or(v, |n| n as u32);
    let s = |k: &str| f.get(k).and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "none").map(str::to_string);
    Some(Button {
        at: [r.x, r.y],
        file,
        frames: Frames { normal: frame("frame", d.normal), pressed: frame("pressedFrame", d.pressed), disabled: frame("disabledFrame", d.disabled), hovered: frame("hoveredFrame", d.hovered) },
        label: s("textString"),
        label_style: button_text(f),
        tooltip: s("tooltipString"),
        sound: s("sound"),
        message: s("onClickMessage"),
        fields: f.clone(),
    })
}

fn numbers(v: Option<&Value>) -> Vec<f32> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(|x| jsonc::num(Some(x))).collect()).unwrap_or_default()
}

fn frames_of(v: Option<&Value>) -> Vec<u32> {
    numbers(v).into_iter().map(|x| x as u32).collect()
}

fn children(node: &Value) -> impl Iterator<Item = &Value> {
    node.get("children").and_then(Value::as_array).into_iter().flatten()
}

impl QuestLogLayout {
    /// To avoid a delay on first open, list every sprite the panel draws
    /// (background, hinge, tab bar, quest icons and their child symbols, page covers, Speech / Cancel buttons and the
    /// templates), so the host can decode them before the first open (`Assets::prefetch_sheets`). Without this the
    /// first open read and decoded each sheet on the window thread.
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        let images = [&self.background, &self.left_hinge, &self.template_gem, &self.template_socket, &self.template_quest_complete];
        for i in images.into_iter().flatten() {
            out.push(&i.file);
        }
        out.push(&self.tabs.file);
        for page in &self.pages {
            for b in &page.buttons {
                out.push(&b.icon);
                out.extend(b.children.iter().map(|c| c.file.as_str()));
            }
            out.extend(page.images.iter().map(|i| i.file.as_str()));
        }
        out.extend([&self.cancel, &self.speech].into_iter().flatten().map(|b| b.file.as_str()));
        out.retain(|f| !f.is_empty());
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Reads the installed layout of `variant` with its `basedOn` chain.
    pub fn load(assets: &Assets, variant: Variant) -> Result<Self, String> {
        Self::from_tree(&crate::inventory_layout::merged(assets, variant.file(), 0), &assets.profile, variant)
    }

    /// `tree` = the merged layout.
    pub fn from_tree(tree: &Value, profile: &Profile, variant: Variant) -> Result<Self, String> {
        let file = variant.file();
        if tree.get("type").and_then(Value::as_str) != Some("QuestLogPanel") {
            return Err(format!("{file}: no QuestLogPanel"));
        }
        let root = tree.get("fields").map(|f| profile.resolve(f)).unwrap_or(Value::Null);
        let get = |name: &str| jsonc::fields(tree, profile, name);
        let need = |name: &str| get(name).ok_or_else(|| format!("{file}: no {name}"));
        let grid_columns = numbers(root.get("gridColumnPositions"));
        let grid_rows = numbers(root.get("gridRowPositions"));
        let tf = need("Tabs")?;
        let count = jsonc::num(tf.get("tabCount")).ok_or_else(|| format!("{file}: Tabs has no tabCount"))? as usize;
        let labels: Vec<String> = (0..count)
            .map(|i| tf.get("textStrings").and_then(|a| a.get(i)).and_then(Value::as_str).unwrap_or("").to_string())
            .collect();
        let tabs = TabBar {
            at: {
                let r = jsonc::rect_of(tf.get("rect"));
                [r.x, r.y]
            },
            file: tf.get("filename").and_then(Value::as_str).ok_or_else(|| format!("{file}: Tabs has no filename"))?.to_string(),
            size: jsonc::xy_of(tf.get("tabSize")),
            padding: jsonc::xy_of(tf.get("tabPadding")),
            active_frames: frames_of(tf.get("activeFrames")),
            inactive_frames: frames_of(tf.get("inactiveFrames")),
            labels,
            style: style_of(tf.get("textStyle").filter(|s| s.is_object()).unwrap_or(&Value::Null)).align(HAlign::Center, VAlign::Center),
            active_color: jsonc::color_of(tf.get("activeTextColor")).unwrap_or(crate::style::WHITE),
            inactive_color: jsonc::color_of(tf.get("inactiveTextColor")).unwrap_or(crate::style::WHITE),
            message: tf.get("onSwitchTabMessage").and_then(Value::as_str).map(str::to_string),
        };
        let mut pages = Vec::with_capacity(count);
        for t in 0..count {
            let name = format!("Tab{t}");
            let page = jsonc::find(tree, &name).ok_or_else(|| format!("{file}: no {name}"))?;
            let mut out = QuestPage::default();
            for c in children(page) {
                let f = c.get("fields").map(|f| profile.resolve(f)).unwrap_or(Value::Null);
                let wname = c.get("name").and_then(Value::as_str);
                match c.get("type").and_then(Value::as_str) {
                    Some("QuestLogButtonWidget") => {
                        let wname = wname.ok_or_else(|| format!("{file}: {name} has an unnamed quest button"))?;
                        let quest = wname
                            .strip_prefix("Quest")
                            .and_then(|n| n.parse::<u8>().ok())
                            .and_then(LogQuest::from_log_index)
                            .ok_or_else(|| format!("{file}: unknown quest button {wname}"))?;
                        let g = jsonc::xy_of(f.get("gridPosition"));
                        let grid = [g[0] as usize, g[1] as usize];
                        let at = match (grid_columns.get(grid[0]), grid_rows.get(grid[1])) {
                            (Some(&x), Some(&y)) => [x, y],
                            _ => return Err(format!("{file}: {wname} grid position {grid:?} is outside the grid")),
                        };
                        let icon = f.get("filename").and_then(Value::as_str).ok_or_else(|| format!("{file}: {wname} has no icon"))?.to_string();
                        let kids = children(c)
                            .filter_map(|k| image(k.get("name").and_then(Value::as_str), &k.get("fields").map(|f| profile.resolve(f)).unwrap_or(Value::Null)))
                            .collect();
                        out.buttons.push(QuestButton { quest, grid, at, icon, children: kids });
                    }
                    Some("ImageWidget") => {
                        if let Some(img) = image(wname, &f)
                            && !out.images.contains(&img)
                        {
                            out.images.push(img);
                        }
                    }
                    _ => {}
                }
            }
            pages.push(out);
        }
        Ok(QuestLogLayout {
            variant,
            anchor: jsonc::xy_of(root.get("anchor")),
            rect: jsonc::rect_of(root.get("rect")),
            panel_scale: jsonc::rect_scale(root.get("rect")),
            grid_columns,
            grid_rows,
            background: get("Background").and_then(|f| image(Some("Background"), &f)),
            left_hinge: get("LeftHinge").and_then(|f| image(Some("LeftHinge"), &f)),
            click_catcher: get("ClickCatcher").map(|f| jsonc::rect_of(f.get("rect"))).unwrap_or_default(),
            title: get("Title").as_ref().map(text_box),
            tabs,
            pages,
            short_description: text_box(&need("ShortDescription")?),
            long_description: text_box(&need("LongDescription")?),
            cancel: get("Cancel").as_ref().and_then(button),
            speech: get("Speech").as_ref().and_then(button),
            template_gem: get("TemplateGem").and_then(|f| image(Some("TemplateGem"), &f)),
            template_socket: get("TemplateSocket").and_then(|f| image(Some("TemplateSocket"), &f)),
            template_quest_complete: get("TemplateQuestComplete").and_then(|f| image(Some("TemplateQuestComplete"), &f)),
        })
    }

    /// The button of a log quest, with its page.
    pub fn button(&self, log_index: u8) -> Option<(usize, &QuestButton)> {
        self.pages.iter().enumerate().find_map(|(p, page)| page.buttons.iter().find(|b| b.quest.log_index == log_index).map(|b| (p, b)))
    }
}

/// Quest names of one `quests.json` language column.
#[derive(Clone, Debug, Default)]
pub struct QuestNames {
    names: HashMap<String, String>,
}

impl QuestNames {
    /// `read` is any installed-file reader (`data/...` path -> bytes); `language` a `quests.json` column (`enUS`, ...).
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>, language: &str) -> Result<Self, String> {
        let bytes = read(QUESTS_STRINGS).map_err(|e| format!("{QUESTS_STRINGS}: {e}"))?;
        Self::parse(&String::from_utf8_lossy(&bytes), language).map_err(|e| format!("{QUESTS_STRINGS}: {e}"))
    }

    pub fn parse(json: &str, language: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        let rows = v.as_array().ok_or("strings table is not an array")?;
        let names = rows
            .iter()
            .filter_map(|r| Some((r.get("Key")?.as_str()?.to_string(), r.get(language)?.as_str()?.to_string())))
            .collect();
        Ok(QuestNames { names })
    }

    /// The installed name, or `None` (nothing is drawn).
    pub fn name(&self, quest: &LogQuest) -> Option<&str> {
        self.names.get(&quest.name_key()).map(String::as_str)
    }

    /// Any installed `quests.json` string by key (progress pages), or `None`.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.names.get(key).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// What the product confirms for this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct QuestLogView<'a> {
    /// The product has quest dialogue for the selected quest; the `Speech` button is shown only then.
    pub dialogue_available: bool,
    /// Confirmed icon frame per log index; missing entries use [`STATIC_ICON_FRAME`].
    pub icon_frames: &'a [Option<u32>],
    /// Confirmed quest progress; None: the selection shows its name only.
    pub progress: Option<progress::QuestProgress<'a>>,
    /// A dialogue replay covers the description area (`quest_speech_panel` HYPOTHESIS).
    pub hide_description: bool,
    /// The live client uses [`progress::Display`] and [`progress::act_unlocked`] to gate the panel.
    /// Locked act tabs are hidden. Quests not yet activated are dark and not selectable. `false` (offline dumps
    /// and fixtures) draws every tab and quest as before.
    pub gated: bool,
    /// The act the player is in (0 = Act I), confirmed by the server's level; its tab and the ones below it are
    /// unlocked even before the quest record arrives.
    pub current_act: Option<usize>,
}

impl QuestLogView<'_> {
    /// Whether act tab `act` is drawn and selectable (module field notes).
    pub fn act_unlocked(&self, act: usize) -> bool {
        !self.gated
            || progress::act_unlocked(self.progress.as_ref().map(|p| p.player), act)
            || self.current_act.is_some_and(|c| act <= c)
    }

    /// The tab shown for a wanted tab: the highest unlocked one at or below it (classic `QUESTLOG_SetActiveAct`).
    pub fn clamp_tab(&self, tab: usize) -> usize {
        (0..=tab).rev().find(|&a| self.act_unlocked(a)).unwrap_or(0)
    }

    /// How the quest of record `record` is drawn; ungated views draw every quest as activated.
    pub fn display(&self, record: u8) -> progress::Display {
        if !self.gated {
            return progress::Display::Active;
        }
        self.progress.as_ref().map_or(progress::Display::Dark, |p| p.display(record))
    }

    /// Whether the quest of record `record` can be selected.
    pub fn selectable(&self, record: u8) -> bool {
        self.display(record) != progress::Display::Dark
    }
}

/// Inactive quests use the dark icon shown in a retail capture. Classic display state 2 draws frame 0x1a.
/// Installed D2R icons also have 27 frames, with the dark picture at frame 26.
pub const DARK_ICON_FRAME: u32 = 26;

/// A request from the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestLogAction {
    /// The panel has already closed itself.
    Close,
    SelectTab(usize),
    SelectQuest(LogQuest),
    PlayDialogue(LogQuest),
}

/// Open state, tab and selection.
#[derive(Default)]
pub struct QuestLogPanel {
    open: bool,
    tab: usize,
    selected: Option<u8>,
}

impl QuestLogPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }
    pub fn tab(&self) -> usize {
        self.tab
    }
    /// Selects a tab (clamped to the layout when drawn).
    pub fn set_tab(&mut self, tab: usize) {
        if tab != self.tab {
            self.tab = tab;
            self.selected = None;
        }
    }
    pub fn selected(&self) -> Option<LogQuest> {
        self.selected.and_then(LogQuest::from_log_index)
    }
    /// Selects a quest and shows its tab.
    pub fn select(&mut self, layout: &QuestLogLayout, log_index: u8) -> bool {
        match layout.button(log_index) {
            Some((page, _)) => {
                self.tab = page;
                self.selected = Some(log_index);
                true
            }
            None => false,
        }
    }

    fn classic_open_rect(mode: UiMode) -> Option<Rect> {
        let UiMode::Classic { viewport, .. } = mode else {
            return None;
        };
        let cscale = mode.scale();
        let (w, h) = (320.0 * cscale, 432.0 * cscale);
        if mode.is_classic_600p() {
            Some(Rect::new(
                viewport.x + mode.classic_left_panel_anchor_x() * viewport.w - w,
                viewport.y + 0.5 * viewport.h - 240.0 * cscale,
                w,
                h,
            ))
        } else {
            Some(Rect::new(viewport.x, viewport.y, w, h))
        }
    }

    /// Output-pixel origin and uniform scale for `layout` in the current [`UiMode`].
    pub fn placement(ui: &Ui<'_>, layout: &QuestLogLayout) -> ([f32; 2], f32) {
        let Some(open) = Self::classic_open_rect(ui.mode) else {
            return (
                ui.anchored(layout.anchor, [layout.rect.x, layout.rect.y]),
                ui.scale * layout.panel_scale,
            );
        };
        let c = layout.click_catcher;
        let (bx, by) = if c.w > 0. && c.h > 0. { (c.x, c.y) } else { (0., 0.) };
        let mut bw = if c.w > 0. && c.h > 0. { c.w } else { layout.rect.w };
        let mut bh = if c.w > 0. && c.h > 0. { c.h } else { layout.rect.h };
        if let Some(bg) = &layout.background
            && let Some(sh) = ui.assets.sheet(&bg.file)
        {
            bw = bw.max(bg.at[0] + sh.frame_w as f32 - bx);
            bh = bh.max(bg.at[1] + sh.h as f32 - by);
        }
        if bw <= 0. {
            bw = 1162.0;
        }
        if bh <= 0. {
            bh = 1508.0;
        }
        let s = (open.w / bw).min(open.h / bh);
        (
            [
                open.x + (open.w - bw * s) * 0.5 - bx * s,
                open.y + (open.h - bh * s) * 0.5 - by * s,
            ],
            s,
        )
    }

    pub fn origin(ui: &Ui<'_>, layout: &QuestLogLayout) -> [f32; 2] {
        Self::placement(ui, layout).0
    }

    /// The panel's mouse area (its `ClickCatcher`) in output pixels.
    pub fn bounds(ui: &Ui<'_>, layout: &QuestLogLayout) -> Rect {
        if let Some(open) = Self::classic_open_rect(ui.mode) {
            return open;
        }
        let (o, scale) = Self::placement(ui, layout);
        let c = layout.click_catcher;
        Rect::new(o[0] + c.x * scale, o[1] + c.y * scale, c.w * scale, c.h * scale)
    }

    /// Draws the open panel and returns the clicked request.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &QuestLogLayout, names: &QuestNames, view: &QuestLogView<'_>) -> Option<QuestLogAction> {
        if !self.open {
            return None;
        }
        let prev_mode = ui.mode;
        let output_scale = ui.scale;
        let (o, s) = Self::placement(ui, layout);
        if let Some(open) = Self::classic_open_rect(prev_mode) {
            // Keep HD sprite lookup inside the classic left-panel opening; 800borderframe supplies the outer frame.
            ui.mode = UiMode::Hd;
            ui.list.rect(open, [0.04, 0.03, 0.025, 1.0]);
        }
        ui.scale = s;
        let px = |r: LRect| Rect::new(o[0] + r.x * s, o[1] + r.y * s, r.w * s, r.h * s);
        let at = |p: [f32; 2]| [o[0] + p[0] * s, o[1] + p[1] * s];
        let assets = ui.assets;
        let mut action = None;
        if self.tab >= layout.pages.len() {
            self.tab = 0;
            self.selected = None;
        }
        // Fall back to the highest unlocked tab and clear any selection that has gone dark.
        let shown_tab = view.clamp_tab(self.tab);
        if shown_tab != self.tab {
            self.set_tab(shown_tab);
        }
        if self.selected().is_some_and(|q| !view.selectable(q.record)) {
            self.selected = None;
        }
        if let Some(bg) = &layout.background {
            ui.image(&bg.file, bg.frame, at(bg.at), [1.; 4]);
        }
        if !prev_mode.is_classic() && let Some(h) = &layout.left_hinge {
            ui.image(&h.file, h.frame, at(h.at), [1.; 4]);
        }
        ui.interact(id(&["quest_log", "click_catcher"]), px(layout.click_catcher), true);
        if let Some(t) = &layout.title {
            let shown = t.text.as_deref().map(|k| assets.text(k)).unwrap_or_default();
            ui.text(&shown, &t.style, px(t.rect));
        }
        // tabs
        let bar = &layout.tabs;
        let sheet = ui.sheet(&bar.file);
        for i in 0..bar.count().min(layout.pages.len()) {
            if !view.act_unlocked(i) {
                continue; // Retail hides tabs for acts the character has yet to reach.
            }
            let r = px(bar.rect(i));
            let active = i == self.tab;
            let resp = ui.interact(id(&["quest_log", "tab", &i.to_string()]), r, true);
            if resp.clicked && !active {
                self.set_tab(i);
                action = Some(QuestLogAction::SelectTab(i));
            }
            let active = i == self.tab;
            if let Some(sh) = &sheet {
                let frames = if active { &bar.active_frames } else { &bar.inactive_frames };
                ui.image_in(sh, frames.get(i).copied().unwrap_or(if active { 0 } else { 1 }), r, [1.; 4]);
            }
            let label = assets.text(&bar.labels[i]);
            ui.text(&label, &bar.style.color(if active { bar.active_color } else { bar.inactive_color }), r);
        }
        // the page
        let page = &layout.pages[self.tab];
        let mut quest_tip: Option<(u8, Rect, String)> = None;
        let polish_on = quest_log_polish_on();
        for b in &page.buttons {
            let Some(sh) = ui.sheet(&b.icon) else { continue };
            let p = at(b.at);
            let r = Rect::new(p[0], p[1], ui.px(sh.frame_w as f32), ui.px(sh.h as f32));
            let selectable = view.selectable(b.quest.record);
            let frame = if selectable {
                view.icon_frames.get(usize::from(b.quest.log_index)).copied().flatten()
                    .or_else(|| completed_icon_frame(view.progress.as_ref(), b.quest.record))
                    .unwrap_or(STATIC_ICON_FRAME)
            } else {
                DARK_ICON_FRAME
            };
            ui.image_in(&sh, frame.min(sh.frames.saturating_sub(1)), r, [1.; 4]);
            crate::quest_select::draw(ui, r, frame, self.selected == Some(b.quest.log_index)); // Socket gem + selection outline
            let resp = ui.interact(id(&["quest_log", "quest", &b.quest.log_index.to_string()]), r, selectable);
            if resp.hovered && polish_on && selectable
                && let Some(name) = names.name(&b.quest).filter(|n| !n.is_empty())
            {
                quest_tip = Some((b.quest.log_index, r, name.to_string()));
            }
            if resp.clicked && selectable {
                self.selected = Some(b.quest.log_index);
                action = Some(QuestLogAction::SelectQuest(b.quest));
            }
        }
        for img in &page.images {
            ui.image(&img.file, img.frame, at(img.at), [1.; 4]);
        }
        // the selection: name, then the confirmed progress page
        let selected = self.selected().filter(|q| page.buttons.iter().any(|b| b.quest == *q));
        if let (Some(q), Some(progress), false) = (selected, &view.progress, view.hide_description)
            && let Some(frame) = progress.tomb_symbol_frame(q.record)
            && let Some(b) = page.buttons.iter().find(|b| b.quest == q)
        {
            for c in b.children.iter().filter(|c| c.name.as_deref() == Some(TAL_RASHA_SYMBOL)) {
                ui.image(&c.file, frame, at([b.at[0] + c.at[0], b.at[1] + c.at[1]]), [1.; 4]);
            }
        }
        if let Some(q) = selected
            && let Some(name) = names.name(&q)
        {
            let d = &layout.short_description;
            let style = if d.rect.h > 0. { d.style } else { d.style.align(d.style.h, VAlign::Top) };
            ui.text(name, &style, px(d.rect));
        }
        if let (Some(q), Some(progress), false) = (selected, &view.progress, view.hide_description)
            && let Some(page) = progress.page(q.record)
            && let Some(text) = page.text(names, assets)
        {
            let d = &layout.long_description;
            draw_wrapped(ui, &text, &d.style, px(d.rect));
        }
        if let (Some(q), Some(b), true) = (selected, &layout.speech, view.dialogue_available) {
            let label = b.label.as_deref().map(|k| assets.text(k)).unwrap_or_default();
            if ui.button("quest_log/speech", &b.file, b.frames, at(b.at), &label, &b.label_style, true, false, b.sound.as_deref()).clicked {
                action = Some(QuestLogAction::PlayDialogue(q));
            }
        }
        let mut close_tip = None;
        if let Some(c) = &layout.cancel
            && let Some(sh) = ui.sheet(&c.file)
        {
            let p = at(c.at);
            let r = Rect::new(p[0], p[1], ui.px(sh.frame_w as f32), ui.px(sh.h as f32));
            if ui.button("quest_log/close", &c.file, c.frames, p, "", &c.label_style, true, false, c.sound.as_deref()).clicked {
                action = Some(QuestLogAction::Close);
            }
            close_tip = c.tooltip.as_deref().map(|key| (r, key, &c.fields));
        }
        ui.mode = prev_mode;
        ui.scale = if prev_mode.is_classic() {
            ui.h / crate::ui::LAYOUT_HEIGHT
        } else {
            output_scale
        };
        if let Some((log_index, area, title)) = quest_tip {
            let style = crate::options::tip_style(ui, &Value::Null);
            ui.tooltip(id(&["quest_log", "quest_tip", &log_index.to_string()]), area, &title, &style);
        }
        if let Some((area, key, fields)) = close_tip {
            let style = crate::options::tip_style(ui, fields);
            ui.tooltip(id(&["quest_log", "close", "tip"]), area, &assets.text(key), &style);
        }
        ui.scale = output_scale;
        if action == Some(QuestLogAction::Close) {
            self.open = false;
        }
        action
    }
}

/// Greedy word wrap, top-aligned lines of the face's line height (`Ui::line_h`, STATIC rule); lines below the box are
/// dropped.
fn draw_wrapped(ui: &mut Ui<'_>, text: &str, st: &Style, area: Rect) {
    let line_h = ui.line_h(st);
    if line_h <= 0. {
        return;
    }
    let max = if area.h > 0. { ((area.h / line_h).floor() as usize).max(1) } else { usize::MAX };
    let one = st.align(st.h, VAlign::Top);
    for (k, l) in wrap_lines(ui, text, st, area.w).iter().take(max).enumerate() {
        ui.text(l, &one, Rect::new(area.x, area.y + line_h * k as f32, area.w, line_h));
    }
}

/// Greedy word wrap of `text` into lines no wider than `w` (a longer word stays on its own line).
fn wrap_lines(ui: &Ui<'_>, text: &str, st: &Style, w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if ui.text_width(&format!("{l} {word}"), st) <= w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

pub mod progress;

#[cfg(test)]
mod tests;
