//! Exercise the hosted Controls panel through the overlay, without a window or a disk-backed settings store.
use super::{Overlay, Screen, VK_ESCAPE};
use crate::assets::GameReader;
use crate::bindings::{self, Bindings, COMMANDS, Input as Binding, KeyRow};
use crate::jsonc::{num, rect_of, xy_of};
use crate::options::{self, Host, HostKeys, KEYS, Options, Page, SETTINGS, Support};
use crate::ui::{Input, Ui, UiState, id};

const W: u32 = 1920;
const H: u32 = 1080;
const DOC: &str = "test-host-keys.json";

fn click(menu: &mut Overlay, cursor: [f32; 2]) {
    for down in [true, false] {
        let input = Input {
            cursor,
            pressed: down,
            down,
            released: !down,
            dt: 1. / 60.,
            ..Default::default()
        };
        assert!(menu.frame(&input, W, H).consumed);
        assert_eq!(menu.screen, Screen::Options);
    }
}

fn controls_tab(ui: &Ui<'_>) -> [f32; 2] {
    let count = options::tab_count(ui.assets);
    let index = (0..count).find(|&i| options::page(ui.assets, i) == Page::KeyBindings).unwrap();
    let tabs = ui.assets.fields(SETTINGS, "OptionsTabs");
    let r = rect_of(tabs.get("rect"));
    let [x, y] = ui.anchored(xy_of(tabs.get("anchor")), [r.x, r.y]);
    let [w, h] = xy_of(tabs.get("tabSize"));
    let pitch = w + xy_of(tabs.get("tabPadding"))[0];
    let offset = index as f32 - (count - 1) as f32 * 0.5;
    [x + ui.px(r.w * 0.5 + offset * pitch), y + ui.px(h * 0.5)]
}

fn action(ui: &Ui<'_>, name: &str) -> [f32; 2] {
    let table = ui.assets.fields(SETTINGS, "ActionButtonsTable");
    let rect = rect_of(table.get("rect"));
    let [mut x, y] = ui.anchored(xy_of(table.get("anchor")), [rect.x, rect.y]);
    let height = ui.px(num(table.get("rowHeight")).unwrap_or(120.));
    for (row, column) in crate::pause::rows(ui, SETTINGS, "ActionButtonsTable")
        .iter().zip(table["columns"].as_array().unwrap()) {
        let width = ui.px(num(column.get("width")).unwrap());
        if row.name == name {
            return [x + width * 0.5, y + height * 0.5];
        }
        x += width;
    }
    panic!("missing action {name}");
}

fn capture(menu: &mut Overlay, command: usize, slot: usize, binding: Binding) {
    let rows = bindings::key_rows_for(true);
    let row = rows.iter().position(|&r| r == KeyRow::Cmd(command)).unwrap();
    let (cursor, offset) = {
        let idle = Input::default();
        let mut state = UiState::default();
        let ui = Ui::new(&menu.assets, &mut menu.fonts, &idle, &mut state, W, H);
        let panel = options::panel_rect(&ui);
        let rect = |name| rect_of(ui.assets.fields(KEYS, name).get("rect"));
        let list = rect("BindingsList");
        let pitch = rect("Template").h;
        let cell = rect(["PrimaryKeyButton", "SecondaryKeyButton"][slot]);
        let center = row as f32 * pitch + cell.h * 0.5;
        let offset = (center - list.h * 0.5).clamp(0., (rows.len() as f32 * pitch - list.h).max(0.));
        let cursor = [
            panel.x + ui.px(list.x + cell.x + cell.w * 0.5),
            panel.y + ui.px(list.y + center - offset),
        ];
        assert!(panel.contains(cursor));
        (cursor, ui.px(offset))
    };
    menu.st.scroll.insert(id(&["options/keys/scroll"]), offset);
    click(menu, cursor);
    assert_eq!(menu.options.selected, Some((command, slot)));
    assert!(menu.options.capturing());
    let consumed = match binding {
        Binding::Key(vk) => menu.key(usize::from(vk)),
        Binding::Mouse(_) => menu.mouse_input(binding, cursor, W, H),
        _ => unreachable!(),
    };
    assert!(consumed && !menu.options.capturing());
    assert_eq!(menu.screen, Screen::Options);
}

#[test]
#[ignore = "requires installed game files for Controls layouts, sprites and fonts"]
fn installed_loot_controls_keyboard_mouse_apply_and_cancel() {
    d2r_assets::gamefiles::require();
    let mut menu = Overlay::new(Box::new(GameReader::new().unwrap()), None).unwrap();
    let host = Host {
        name: "test",
        option: |_| Support::Applies,
        command: |_| Support::Applies,
        keys: Some(HostKeys { doc: DOC, defaults: Bindings::default, revision: 0, previous: options::no_previous, hidden: |_| Vec::new() }),
    };
    menu.options.set_host(host);
    menu.open(Screen::Options);
    let (tab, apply, cancel) = {
        let mut state = UiState::default();
        let idle = Input::default();
        let ui = Ui::new(&menu.assets, &mut menu.fonts, &idle, &mut state, W, H);
        (controls_tab(&ui), action(&ui, "AcceptButton"), action(&ui, "CancelButton"))
    };
    click(&mut menu, tab);
    assert_eq!(options::page(&menu.assets, menu.options.tab), Page::KeyBindings);
    let command = |name: &str| COMMANDS.iter().position(|c| c.id == name).unwrap();
    let open = command("loot_filter");
    let reveal = command("show_items_unfiltered");
    let store = menu.options.store.clone();
    let document = |name: &str| store.read().unwrap().read_doc(name).unwrap();
    let initial = menu.options.bindings().clone();
    assert!(initial.unbound(open) && initial.unbound(reveal));

    let mut expected = initial.clone();
    for (ci, slot, input) in [
        (open, 0, Binding::Key(0x78)),
        (open, 1, Binding::Mouse(4)),
        (reveal, 0, Binding::Key(0xdc)),
        (reveal, 1, Binding::Mouse(5)),
    ] {
        capture(&mut menu, ci, slot, input);
        expected.assign(ci, slot, input);
        assert_eq!(menu.options.edit.get(ci, slot), Some(input));
        assert_eq!(menu.options.bindings(), &initial);
        assert!(menu.options.dirty());
        assert_eq!(document(DOC), None);
    }
    click(&mut menu, apply);
    assert_eq!(menu.options.last_error, None);
    assert!(!menu.options.dirty());
    assert_eq!(menu.options.bindings(), &expected);
    let committed = document(DOC).expect("Apply must write the host bindings");
    assert_eq!(document(bindings::DOC), None);

    // Escape only cancels capture. Discard must also undo both displaced assignments.
    capture(&mut menu, open, 0, Binding::Key(VK_ESCAPE as u16));
    assert_eq!(menu.options.edit, expected);
    assert!(!menu.options.dirty());
    capture(&mut menu, reveal, 0, Binding::Key(0x78));
    capture(&mut menu, open, 1, Binding::Mouse(5));
    assert_eq!(menu.options.edit.get(open, 0), None);
    assert_eq!(menu.options.edit.get(reveal, 1), None);
    assert!(menu.options.dirty());
    click(&mut menu, cancel);
    assert!(!menu.options.dirty());
    assert_eq!(menu.options.edit, expected);
    assert_eq!(menu.options.bindings(), &expected);
    assert_eq!(document(DOC).as_deref(), Some(committed.as_str()));
    assert_eq!(document(bindings::DOC), None);

    let mut reopened = Options::new(store.clone());
    reopened.set_host(host);
    assert_eq!(reopened.last_error, None);
    assert_eq!(reopened.bindings(), &expected);
}
