use super::*;
use crate::settings::{Draft, Running, TYPES};
use native_windows_gui as nwg;
use nwg::{Button, CheckBox, CheckBoxState, ControlHandle, Label, TextBox, TextInput, Window};
use std::{cell::RefCell, path::Path, process::Command};

const FILE: &str = "./bjd.toml";
const LEFT: i32 = 334;
const WIDTH: i32 = 558;

// Windows applies the desktop DPI scale. Fit the remaining logical space
// once at startup so dynamic rows use exactly the same grid as static controls.
fn layout_scale(width: i32, height: i32) -> f64 {
    let horizontal = f64::from(width - 40) / 912.0;
    let vertical = f64::from(height - 96) / 644.0;
    horizontal.min(vertical).clamp(0.75, 1.65)
}

fn px(value: i32) -> i32 {
    static SCALE: std::sync::LazyLock<f64> =
        std::sync::LazyLock::new(|| layout_scale(nwg::Monitor::width(), nwg::Monitor::height()));
    (f64::from(value) * *SCALE).round() as i32
}

fn scaled(x: i32, y: i32) -> (i32, i32) {
    (px(x), px(y))
}

// Always scale from the original grid so repeated size changes do not accumulate rounding errors.
#[derive(Clone, Copy)]
struct Layout(f64);

impl Layout {
    fn selected(index: usize) -> Self {
        let size = TEXT_SIZES[index].1;
        Self(f64::from(size) / f64::from(TEXT_SIZES[0].1))
    }

    fn units(self, value: i32) -> i32 {
        (f64::from(px(value)) * self.0).round() as i32
    }
}

// NWG controls expose the same sizing methods without a common layout trait.
macro_rules! place {
    ($layout:expr, $control:expr, $x:expr, $y:expr, $width:expr, $height:expr) => {{
        let control = &$control;
        control.set_position($layout.units($x), $layout.units($y));
        control.set_size($layout.units($width) as u32, $layout.units($height) as u32);
    }};
}

fn label(window: &Window, text: &str) -> Result<Label> {
    let mut control = Label::default();
    Label::builder()
        .parent(window)
        .text(text)
        .build(&mut control)?;
    Ok(control)
}
fn button(window: &Window, text: &str) -> Result<Button> {
    let mut control = Button::default();
    Button::builder()
        .parent(window)
        .text(text)
        .build(&mut control)?;
    Ok(control)
}
fn input(window: &Window) -> Result<TextInput> {
    let mut control = TextInput::default();
    TextInput::builder().parent(window).build(&mut control)?;
    Ok(control)
}
fn multiline(window: &Window, readonly: bool) -> Result<TextBox> {
    use nwg::TextBoxFlags as Flags;
    let mut control = TextBox::default();
    TextBox::builder()
        .parent(window)
        .readonly(readonly)
        .flags(Flags::VISIBLE | Flags::VSCROLL | Flags::AUTOVSCROLL | Flags::TAB_STOP)
        .limit(1048576)
        .build(&mut control)?;
    Ok(control)
}
fn check(window: &Window, text: &str) -> Result<CheckBox> {
    let mut control = CheckBox::default();
    CheckBox::builder()
        .parent(window)
        .text(text)
        .build(&mut control)?;
    Ok(control)
}
fn checked(value: bool) -> CheckBoxState {
    if value {
        CheckBoxState::Checked
    } else {
        CheckBoxState::Unchecked
    }
}

struct Row {
    caption: Label,
    input: TextInput,
    browse: Button,
}

struct Form {
    heading: Label,
    enabled: CheckBox,
    writable: CheckBox,
    ip: TextInput,
    port: TextInput,
    rows: Vec<Row>,
    entry_label: Label,
    entries: TextBox,
    name: TextInput,
    value: TextInput,
    append: Button,
    allow: TextBox,
    labels: Vec<Label>,
}

impl Form {
    fn build(window: &Window) -> Result<Self> {
        let mut rows = Vec::new();
        for _ in 0..4 {
            rows.push(Row {
                caption: label(window, "")?,
                input: input(window)?,
                browse: button(window, "参照…")?,
            });
        }
        Ok(Self {
            heading: label(window, "")?,
            enabled: check(window, "このサーバーを使用する")?,
            writable: check(window, "")?,
            ip: input(window)?,
            port: input(window)?,
            rows,
            entry_label: label(window, "")?,
            name: input(window)?,
            value: input(window)?,
            append: button(window, "行を追加")?,
            entries: multiline(window, false)?,
            allow: multiline(window, false)?,
            labels: vec![
                label(window, "待受 IP アドレス")?,
                label(window, "ポート")?,
                label(
                    window,
                    "アクセス制御（ACL）　許可する IP または CIDR を 1 行ずつ入力",
                )?,
                label(
                    window,
                    "空欄はこの PC のみ。指定時は一覧内の接続元のみ許可。",
                )?,
            ],
        })
    }

    fn layout_fields(&self, layout: Layout, draft: Option<&Draft>) {
        for (index, row) in self.rows.iter().enumerate() {
            let y = 149 + index as i32 * 39;
            let browse = draft
                .and_then(|d| d.fields.get(index))
                .is_some_and(|((key, _), _)| matches!(*key, "root" | "certificate"));
            place!(layout, row.caption, LEFT, y + 4, 155, 25);
            place!(
                layout,
                row.input,
                492,
                y,
                if browse { 312 } else { 400 },
                27
            );
            place!(layout, row.browse, 814, y - 2, 78, 32);
        }
        let y = 154 + 39 * draft.map_or(0, |d| d.fields.len() as i32);
        place!(layout, self.entry_label, LEFT, y, WIDTH, 25);
        place!(layout, self.name, LEFT, y + 26, 214, 27);
        place!(layout, self.value, 556, y + 26, 232, 27);
        place!(layout, self.append, 796, y + 24, 96, 32);
        place!(layout, self.entries, LEFT, y + 60, WIDTH, 368 - y);
    }

    fn show(&self, draft: Option<&Draft>) {
        self.enabled.set_enabled(draft.is_some());
        self.ip.set_enabled(draft.is_some());
        self.port.set_enabled(draft.is_some());
        self.allow.set_enabled(draft.is_some());
        self.heading
            .set_text(draft.map_or("サーバーを追加してください", |d| d.title));
        self.ip.set_text(draft.map_or("", |d| &d.ip));
        self.port.set_text(draft.map_or("", |d| &d.port));
        self.enabled
            .set_check_state(checked(draft.is_some_and(|d| d.enabled)));
        self.allow.set_text_unix2dos(draft.map_or("", |d| &d.allow));
        let writable = draft.and_then(Draft::write_label);
        self.writable.set_visible(writable.is_some());
        self.writable.set_text(writable.unwrap_or_default());
        self.writable
            .set_check_state(checked(draft.is_some_and(|d| d.writable)));
        for (index, row) in self.rows.iter().enumerate() {
            let field = draft.and_then(|d| d.fields.get(index));
            row.caption.set_visible(field.is_some());
            row.input.set_visible(field.is_some());
            row.browse.set_visible(false);
            if let Some(((key, caption), value)) = field {
                let browse = matches!(*key, "root" | "certificate");
                row.caption.set_text(caption);
                row.input.set_text(value);
                row.browse.set_visible(browse);
            }
        }
        let title = draft.and_then(Draft::entry_label);
        self.entry_label.set_visible(title.is_some());
        self.entries.set_visible(title.is_some());
        self.name.set_visible(title.is_some());
        self.value.set_visible(title.is_some());
        self.append.set_visible(title.is_some());
        self.name.set_text("");
        self.value.set_text("");
        if let (Some(title), Some(d)) = (title, draft) {
            self.entry_label.set_text(title);

            let (name, value) = match d.kind {
                "dns" | "dns_tcp" => ("ホスト名", "IP アドレス"),
                "dhcp" => ("MAC アドレス", "割り当てる IPv4"),
                _ => ("ユーザー名", "環境変数名"),
            };
            self.name.set_placeholder_text(Some(name));
            self.value.set_placeholder_text(Some(value));
            self.entries.set_text_unix2dos(&d.entries);
        }
    }

    fn capture(&self, d: &mut Draft) {
        d.enabled = self.enabled.check_state() == CheckBoxState::Checked;
        d.ip = self.ip.text();
        d.port = self.port.text();
        d.allow = self.allow.text().replace("\r\n", "\n");
        for (row, (_, text)) in self.rows.iter().zip(&mut d.fields) {
            *text = row.input.text();
        }
        if d.entry_label().is_some() {
            d.entries = self.entries.text().replace("\r\n", "\n");
            let name = self.name.text();
            let value = self.value.text();
            if !name.trim().is_empty() || !value.trim().is_empty() {
                if !d.entries.is_empty() && !d.entries.ends_with('\n') {
                    d.entries.push('\n');
                }
                d.entries
                    .push_str(&format!("{} = {}", name.trim(), value.trim()));
            }
        }
        if d.write_label().is_some() {
            d.writable = self.writable.check_state() == CheckBoxState::Checked;
        }
    }

    fn browse(&self, parent: ControlHandle, handle: ControlHandle, draft: &Draft) -> Result<()> {
        for (row, ((key, caption), _)) in self.rows.iter().zip(&draft.fields) {
            if row.browse.handle == handle {
                let mut dialog = nwg::FileDialog::default();
                let action = if *key == "root" {
                    nwg::FileDialogAction::OpenDirectory
                } else {
                    nwg::FileDialogAction::Open
                };
                nwg::FileDialog::builder()
                    .title(*caption)
                    .action(action)
                    .build(&mut dialog)?;
                if dialog.run(Some(parent)) {
                    row.input
                        .set_text(&dialog.get_selected_item()?.to_string_lossy());
                }
            }
        }
        Ok(())
    }
}

const TEXT_SIZES: [(&str, i32, i32); 3] = [("大", 17, 23), ("中", 14, 20), ("小", 12, 18)];

fn preference_dir() -> Result<PathBuf> {
    let local = env::var_os("LOCALAPPDATA").context("ユーザーの設定フォルダーが見つかりません")?;
    Ok(PathBuf::from(local).join("BlackJumboDog"))
}

fn load_text_size(directory: &Path) -> usize {
    fs::read_to_string(directory.join("text-size"))
        .ok()
        .and_then(|value| TEXT_SIZES.iter().position(|size| size.0 == value.trim()))
        .unwrap_or_default()
}

fn save_text_size(directory: &Path, size: &str) -> Result<()> {
    use std::io::Write;

    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(size.as_bytes())?;
    file.persist(directory.join("text-size"))?;
    Ok(())
}

fn make_font(size: i32, weight: u32) -> Result<nwg::Font> {
    let mut font = nwg::Font::default();
    nwg::Font::builder()
        .family("Yu Gothic UI")
        .size(px(size).max(12) as u32)
        .weight(weight)
        .build(&mut font)?;
    Ok(font)
}

struct Manager {
    parent: ControlHandle,
    form: Form,
    list: nwg::ListBox<String>,
    kinds: nwg::ComboBox<String>,
    add: Button,
    remove: Button,
    toggle: Button,
    reload: Button,
    validate: Button,
    apply: Button,
    edit: Button,
    status: Label,
    listeners: TextBox,
    labels: Vec<Label>,
    title: Label,
    text_size: nwg::ComboBox<String>,
    fonts: Vec<(nwg::Font, nwg::Font)>,
    drafts: Vec<Draft>,
    original: Vec<Draft>,
    selected: Option<usize>,
    source: String,
    running: Option<Running>,
}

impl Manager {
    fn build(window: &Window, initial_size: usize) -> Result<Self> {
        let mut fonts = Vec::new();
        for (_, body, heading) in TEXT_SIZES {
            fonts.push((make_font(body, 400)?, make_font(heading, 700)?));
        }
        let mut text_size = nwg::ComboBox::default();
        nwg::ComboBox::builder()
            .parent(window)
            .collection(TEXT_SIZES.iter().map(|size| size.0.to_owned()).collect())
            .selected_index(Some(initial_size))
            .build(&mut text_size)?;
        let mut list = nwg::ListBox::default();
        nwg::ListBox::builder().parent(window).build(&mut list)?;
        let mut kinds = nwg::ComboBox::default();
        nwg::ComboBox::builder()
            .parent(window)
            .collection(TYPES.iter().map(|t| t.1.to_owned()).collect())
            .selected_index(Some(0))
            .build(&mut kinds)?;
        let form = Form::build(window)?;
        let title = label(window, "BlackJumboDog")?;
        let manager = Self {
            parent: window.handle,
            form,
            list,
            kinds,
            add: button(window, "追加")?,
            remove: button(window, "選択したサーバーを削除")?,
            toggle: button(window, "開始")?,
            reload: button(window, "再読込")?,
            edit: button(window, "メモ帳で開く")?,
            validate: button(window, "設定を検査")?,
            apply: button(window, "保存して反映")?,
            status: label(window, "停止中")?,
            listeners: multiline(window, true)?,
            labels: vec![
                label(window, "文字サイズ")?,
                label(window, "全サーバーに反映")?,
            ],
            title,
            text_size,
            fonts,
            drafts: vec![],
            original: vec![],
            selected: None,
            source: String::new(),
            running: None,
        };
        manager.apply_text_size(window);
        Ok(manager)
    }

    fn layout(&self) -> Layout {
        Layout::selected(self.text_size.selection().unwrap_or_default())
    }

    fn apply_text_size(&self, window: &Window) {
        let (body, heading) = &self.fonts[self.text_size.selection().unwrap_or_default()];
        let body = Some(body);
        let form = &self.form;
        self.title.set_font(Some(heading));
        form.heading.set_font(Some(heading));
        for label in self.labels.iter().chain(&form.labels) {
            label.set_font(body);
        }
        self.status.set_font(body);
        self.list.set_font(body);
        self.kinds.set_font(body);
        self.text_size.set_font(body);
        self.listeners.set_font(body);
        for button in [
            &self.add,
            &self.remove,
            &self.toggle,
            &self.reload,
            &self.edit,
            &self.validate,
            &self.apply,
            &form.append,
        ] {
            button.set_font(body);
        }
        form.enabled.set_font(body);
        form.writable.set_font(body);
        for input in [&form.ip, &form.port, &form.name, &form.value] {
            input.set_font(body);
        }
        for row in &form.rows {
            row.caption.set_font(body);
            row.input.set_font(body);
            row.browse.set_font(body);
        }
        form.entry_label.set_font(body);
        form.entries.set_font(body);
        form.allow.set_font(body);

        let layout = self.layout();
        window.set_size(layout.units(912) as u32, layout.units(644) as u32);
        place!(layout, self.title, 20, 25, 286, 30);
        place!(layout, self.labels[0], 712, 28, 94, 25);
        place!(layout, self.text_size, 808, 25, 84, 130);
        place!(layout, self.kinds, 20, 74, 208, 300);
        place!(layout, self.add, 236, 70, 74, 32);
        place!(layout, self.list, 20, 114, 290, 222);
        place!(layout, self.remove, 20, 342, 290, 32);
        place!(layout, self.status, 20, 400, 186, 25);
        place!(layout, self.toggle, 208, 395, 102, 32);
        place!(layout, self.listeners, 20, 437, 290, 135);
        place!(layout, self.reload, 20, 592, 110, 32);
        place!(layout, self.edit, 138, 592, 172, 32);
        place!(layout, self.labels[1], LEFT, 598, 232, 25);
        place!(layout, self.validate, 570, 592, 142, 32);
        place!(layout, self.apply, 722, 592, 170, 32);

        place!(layout, form.heading, LEFT, 27, 325, 30);
        place!(layout, form.enabled, LEFT, 74, 248, 26);
        place!(layout, form.writable, 585, 74, 307, 26);
        place!(layout, form.labels[0], LEFT, 114, 150, 25);
        place!(layout, form.ip, 492, 110, 236, 27);
        place!(layout, form.labels[1], 742, 114, 56, 25);
        place!(layout, form.port, 800, 110, 92, 27);
        place!(layout, form.labels[2], LEFT, 440, WIDTH, 25);
        place!(layout, form.allow, LEFT, 467, WIDTH, 79);
        place!(layout, form.labels[3], LEFT, 552, WIDTH, 25);
        form.layout_fields(layout, self.selected.map(|i| &self.drafts[i]));
    }

    fn confirm(&self, content: &str) -> bool {
        nwg::modal_message(
            self.parent,
            &nwg::MessageParams {
                title: "BlackJumboDog",
                content,
                buttons: nwg::MessageButtons::YesNo,
                icons: nwg::MessageIcons::Question,
            },
        ) == nwg::MessageChoice::Yes
    }
    fn capture(&mut self) {
        if let Some(i) = self.selected {
            self.form.capture(&mut self.drafts[i]);
        }
    }
    fn discard(&mut self) -> bool {
        self.capture();
        self.drafts == self.original || self.confirm("保存していない設定を破棄しますか？")
    }
    fn select(&mut self, index: usize) {
        self.selected = self.drafts.len().checked_sub(1).map(|last| index.min(last));
        self.list.set_collection(
            self.drafts
                .iter()
                .map(|d| {
                    let prefix = if d.enabled { "" } else { "[無効] " };
                    format!("{prefix}{}   {}:{}", d.title, d.ip, d.port)
                })
                .collect(),
        );
        self.list.set_selection(self.selected);
        self.remove.set_enabled(self.selected.is_some());
        let draft = self.selected.map(|i| &self.drafts[i]);
        self.form.layout_fields(self.layout(), draft);
        self.form.show(draft);
    }
    fn status(&self) {
        if let Some((_, listeners)) = &self.running {
            self.toggle.set_text("停止");
            self.status.set_text(if listeners.is_empty() {
                "有効な設定なし"
            } else {
                "稼働中"
            });
            self.listeners.set_text(listeners);
        } else {
            self.status.set_text("停止中");
            self.toggle.set_text("開始");
            self.listeners.set_text("");
        }
    }
    fn load(&mut self) -> Result<()> {
        let source = match fs::read_to_string(FILE) {
            Ok(source) => source,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.source.clear();
                self.drafts.clear();
                self.original.clear();
                self.select(0);
                return Ok(());
            }
            Err(e) => return Err(e).context("bjd.toml を読み込めません"),
        };
        let drafts = settings::read(&source)?;
        self.source = source;
        self.original = drafts.clone();
        self.drafts = drafts;
        self.select(self.selected.unwrap_or_default());
        Ok(())
    }
    fn start(&mut self) -> Result<()> {
        ensure!(
            fs::read_to_string(FILE)? == self.source,
            "外部で設定が変わりました。再読込してください。"
        );
        self.running = Some(launch(prepared(&self.source)?)?);
        Ok(())
    }
    fn click(&mut self, handle: ControlHandle) -> Result<()> {
        self.capture();
        if handle == self.form.append.handle {
            if let Some(i) = self.selected {
                ensure!(
                    !self.form.name.text().trim().is_empty(),
                    "左の欄に名前を入力してください"
                );
                self.form.show(Some(&self.drafts[i]));
                self.form.name.set_focus();
            }
        } else if handle == self.add.handle {
            let kind = self
                .kinds
                .selection()
                .context("サーバーの種類を選択してください")?;
            self.drafts.push(Draft::new(kind));
            self.select(self.drafts.len() - 1);
        } else if handle == self.remove.handle {
            if let Some(i) = self.selected
                && self.confirm("一覧からこのサーバーを削除しますか？")
            {
                self.drafts.remove(i);
                self.select(i);
            }
        } else if handle == self.toggle.handle {
            if self.running.take().is_none() {
                ensure!(
                    self.original == self.drafts,
                    "編集した設定を保存してから開始してください。"
                );
                self.start()?;
            }
        } else if handle == self.reload.handle {
            ensure!(
                self.running.is_none(),
                "再読込の前にサーバーを停止してください。"
            );
            if self.discard() {
                self.load()?;
            }
        } else if handle == self.edit.handle {
            Command::new("notepad.exe").arg(FILE).spawn()?;
        } else if handle == self.validate.handle {
            prepared(&settings::encode(&self.drafts)?)?;
            nwg::modal_info_message(
                self.parent,
                "設定を検査",
                "設定は有効です。ポートの空きは開始時に確認します。",
            );
        } else if handle == self.apply.handle {
            let source = settings::encode(&self.drafts)?;
            let drafts = settings::read(&source)?;
            if self.running.is_some()
                && !self.confirm(
                    "全サーバーを再起動して反映します。処理中の接続は終了します。続けますか？",
                )
            {
                return Ok(());
            }
            settings::apply(Path::new(FILE), &self.source, &source, &mut self.running)?;
            self.source = source;
            self.original = drafts.clone();
            self.drafts = drafts;
            self.select(self.selected.unwrap_or_default());
            self.status();
            nwg::modal_info_message(
                self.parent,
                "BlackJumboDog",
                if self.running.is_some() {
                    "設定を保存して反映しました。"
                } else {
                    "設定を保存しました。「開始」で起動できます。"
                },
            );
        } else if let Some(i) = self.selected {
            self.form.browse(self.parent, handle, &self.drafts[i])?;
        }
        Ok(())
    }
}

pub fn run() -> Result<()> {
    nwg::init()?;
    let mut window = Window::default();
    Window::builder()
        .title("BlackJumboDog  |  サーバー管理")
        .size(scaled(912, 644))
        .center(true)
        .flags(nwg::WindowFlags::WINDOW | nwg::WindowFlags::MINIMIZE_BOX)
        .build(&mut window)?;
    let initial_size = preference_dir()
        .map(|dir| load_text_size(&dir))
        .unwrap_or_default();
    let mut app = Manager::build(&window, initial_size)?;
    app.select(0);
    window.set_visible(true);
    if let Err(error) = app.load().and_then(|_| {
        if app.source.is_empty() {
            Ok(())
        } else {
            app.start()
        }
    }) {
        nwg::modal_error_message(&window, "起動できませんでした", &format!("{error:#}"));
    }
    app.status();
    let current_size = std::cell::Cell::new(initial_size);
    let state = RefCell::new(app);
    let handle = window.handle;
    let handler = nwg::full_bind_event_handler(&handle, move |event, data, handle| {
        let Ok(mut app) = state.try_borrow_mut() else {
            return;
        };
        match event {
            nwg::Event::OnWindowClose => {
                if app.discard() {
                    nwg::stop_thread_dispatch();
                } else if let nwg::EventData::OnWindowClose(close) = data {
                    close.close(false);
                }
            }
            nwg::Event::OnComboxBoxSelection if handle == app.text_size.handle => {
                let Some(index) = app.text_size.selection() else {
                    return;
                };
                if current_size.replace(index) == index {
                    return;
                }
                app.apply_text_size(&window);
                let size = TEXT_SIZES[index].0;
                let question = format!(
                    "文字サイズ「{size}」を次回起動時も使用しますか？

「はい」を選ぶと文字サイズだけを保存します。
編集中のサーバー設定は保存・反映されません。"
                );
                if app.confirm(&question)
                    && let Err(error) = preference_dir().and_then(|dir| save_text_size(&dir, size))
                {
                    nwg::modal_error_message(
                        app.parent,
                        "文字サイズを保存できませんでした",
                        &format!("{error:#}"),
                    );
                }
            }
            nwg::Event::OnListBoxSelect if handle == app.list.handle => {
                if let Some(i) = app.list.selection() {
                    app.capture();
                    app.select(i);
                }
            }
            nwg::Event::OnButtonClick => {
                let result = app.click(handle);
                app.status();
                if let Err(e) = result {
                    nwg::modal_error_message(
                        app.parent,
                        "設定を確認してください",
                        &format!("{e:#}"),
                    );
                }
            }
            _ => (),
        }
    });
    nwg::dispatch_thread_events();
    nwg::unbind_event_handler(&handler);
    Ok(())
}

#[test]
fn form_keeps_unsaved_values_across_server_selection() -> Result<()> {
    nwg::init()?;
    let mut window = Window::default();
    Window::builder()
        .flags(nwg::WindowFlags::WINDOW)
        .build(&mut window)?;
    let mut app = Manager::build(&window, 0)?;
    app.drafts = settings::read(include_str!("../bjd.toml"))?;
    app.select(0);
    app.form.port.set_text("8181");
    app.form.rows[0].input.set_text("公開");
    app.capture();
    app.select(1);
    app.form.name.set_text("new.test");
    app.form.value.set_text("::1");
    assert_eq!(app.text_size.selection(), Some(0));
    let original = [
        window.size(),
        app.apply.size(),
        app.form.name.size(),
        app.form.allow.size(),
    ];
    for index in [1, 2, 0] {
        app.text_size.set_selection(Some(index));
        app.apply_text_size(&window);
        let current = [
            window.size(),
            app.apply.size(),
            app.form.name.size(),
            app.form.allow.size(),
        ];
        for ((w, h), (ow, oh)) in current.into_iter().zip(original) {
            if index == 0 {
                assert_eq!((w, h), (ow, oh));
            } else {
                assert!(w < ow && h < oh);
            }
        }
        assert_eq!(app.form.name.text(), "new.test");
        assert_eq!(app.form.value.text(), "::1");
        assert_eq!(
            app.form.name.font().unwrap().handle,
            app.fonts[index].0.handle
        );
        assert_eq!(app.title.font().unwrap().handle, app.fonts[index].1.handle);
    }
    app.text_size.set_selection(Some(2));
    app.apply_text_size(&window);
    let small_entry = app.form.name.size();
    app.click(app.form.append.handle)?;
    app.capture();
    app.select(0);
    assert_eq!(app.form.port.text(), "8181");
    assert_eq!(app.form.rows[0].input.text(), "公開");
    assert!(app.form.rows[0].input.size().0 < px(312) as u32);
    app.select(1);
    assert_eq!(app.form.name.size(), small_entry);
    let updated = settings::read(&settings::encode(&app.drafts)?)?;
    assert!(updated[1].entries.contains("new.test = ::1"));
    Ok(())
}

#[test]
fn larger_text_and_window_fit_common_desktops() {
    for (width, height) in [
        (1024, 768),
        (1280, 720),
        (1366, 768),
        (1920, 1080),
        (2560, 1440),
        (3840, 2160),
    ] {
        let scale = layout_scale(width, height);
        assert!((17.0 * scale).round() >= 16.0);
        assert!((912.0 * scale).round() <= f64::from(width - 40));
        assert!((644.0 * scale).round() <= f64::from(height - 96));
    }
    assert!(layout_scale(1920, 1080) > layout_scale(1366, 768));
}

#[test]
fn text_size_is_saved_independently() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("BlackJumboDog");
    assert_eq!(load_text_size(&dir), 0);
    for (index, name) in [(2, "小"), (1, "中"), (0, "大")] {
        save_text_size(&dir, name)?;
        assert_eq!(load_text_size(&dir), index);
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
    }
    fs::write(dir.join("text-size"), "invalid")?;
    assert_eq!(load_text_size(&dir), 0);
    Ok(())
}
