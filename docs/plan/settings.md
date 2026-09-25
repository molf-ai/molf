# Настройки, клавиши, палитра

Три файла JSONC со схемами, у каждого один владелец. Окон настроек и биндов
нет: файлы правятся руками и перечитываются на лету.

## Файлы

**C1. Владельцы** (спека S1). `settings.json` и `keymap.json` читает окно,
`daemon.json` — демон. Окно не присылает свой конфиг демону при подключении.

**C2. Умолчания и слои** (спека S2–S5). Умолчания — встроенный JSONC на
каждый файл; отсутствующий файл — умолчания, не ошибка. Слои defaults → user:
объекты сливаются, массивы заменяются. Неизвестные ключи сохраняются. Схемы
пишутся рядом (`schemas/`) при изменении.

**C3. Ошибка знает своё место** (спека S7, K4). Битый файл не применяется
целиком — остаётся последняя корректная конфигурация; неверный ключ — только
он. Проблема показывается с файлом, строкой и колонкой, у незнакомой команды —
«did you mean». Где именно показывается — значок с числом проблем в углу окна,
по клику список — допущение; сейчас он в верхней полосе окна. Каждый вид
проблемы — своё целое сообщение каталога, текст разборщика — только
непереведённой подробностью (D91). Проблемы файла состояния демона
показываются тем же значком (PR6).

**C4. Перечитка на лету** (спека S11, K3). Вотч каталога, а не inode;
удаление файла — переход к умолчаниям; сохранение через rename не теряет
следующие события. После события — 100 мс тишины (не дольше секунды подряд)
и перечитка; без событий поток спит, ничего не тикает (D112). Тема, шрифт,
клавиши, `tray` — сразу; `shell` и `shell_integration` — для новых сессий;
`scrollback` — без сброса живых терминалов.

**C5. Открыть файл.** `settings::OpenFile`, `keymap::OpenFile`,
`daemon::OpenFile` открывают файл в новой вкладке терминала редактором из
`$VISUAL` / `$EDITOR`, без них — системным обработчиком. Своего редактора в
окне нет. — допущение.

## Ключи

`settings.json`:

```jsonc
{
  "$schema": "./schemas/settings.json",
  "appearance": { "mode": "system", "light": "…", "dark": "…", "language": "system" },
  "terminal": {
    "font_family": "Lilex", "font_size": 13, "palette": null, "cursor": "block",
    "bell": "visual", "confirm_multiline_paste": true, "primary_selection": true
  },
  "sidebar": { "side": "left" },
  "agent": { "notify": "done" },
  "voice": { "record": ["pw-record", "…"] }
}
```

`daemon.json`:

```jsonc
{
  "$schema": "./schemas/daemon.json",
  "idle_exit_seconds": 1,
  "tray": true,
  "terminal": { "shell": null, "scrollback": 10000, "shell_integration": true },
  "sessions": { "names_from_prompt": true, "names_from_agent": true },
  "voice": { "provider": "gemini", "mode": "smart", "languages": [], "vocabulary": [],
             "gemini": { "api_key": null, "model": "gemini-3.5-transcribe" } }
}
```

Форма и числа — допущения; значение каждого ключа описано там, где он
действует ([terminal.md](terminal.md#настройки-терминала),
[sessions.md](sessions.md), [windowing.md](windowing.md#окна),
[voice.md](voice.md#настройки), [tray.md](tray.md#настройки)).

## Клавиши

**C6. `keymap.json`** (спека K1). Объект с `$schema` и массивом `bindings`;
секция без `context` действует везде; значение — имя команды, `[имя,
аргумент]` или `null` для отвязки.

**C7. Слои** (спека K2). `default.json` → `default-linux.json` /
`default-macos.json` → `keymap.json` пользователя. Платформа — параметр
загрузчика, оба набора проверяются тестами на одной машине.

**C8. molf-first, скупые умолчания** (спека K5). Объявленное в keymap
принадлежит приложению и в терминале; необъявленное доходит до pty.
Умолчания — в зоне `ctrl-shift-*` на Linux и `cmd-*` на macOS; исключения ради
привычки GNOME Terminal и kitty — `ctrl-pageup/pagedown` и `alt-1..9`;
по просьбе владельца — `ctrl-1..5` на строки списка сессий (D109, только
Linux). В контексте `Terminal` у программы забраны ещё `ctrl-q` (диктовка,
V1), `shift-pageup/pagedown/home/end` (прокрутка, T6) и `escape` на время
записи (V5); простые клавиши есть только в контекстах, у которых фокус свой
(`SessionList`, `SearchBar`, `Dragging`, `SessionSwitcher`).
Аккордов на префиксах оболочки нет. Клавишу возвращают терминалу строкой
`["terminal::SendKeystroke", "ctrl-shift-c"]` в контексте `Terminal`.
Библиотечные биндинги gpui-component не очищаются — иначе мертвы поля ввода.

**C9. Контексты:** `Workspace` (корень окна), `Terminal`, `SearchBar`,
`SessionList`, `SessionSwitcher`, `CommandPalette`, `Dragging` (флаг корня во
время жеста); флаг `dictating` у `Terminal`, пока идёт запись
(`Terminal && dictating`, V5).

**C10. Команды** — у каждой человеческое имя ключом каталога, объявленное
рядом с действием (спека K10):

| пространство | команды |
|---|---|
| `workspace` | из [windowing.md](windowing.md#клавиатура), плюс `CommandPalette`, `SwitchSession`, `NewWindow` |
| `sessions` | `SelectNext`, `SelectPrevious`, `Show`, `ShowNth(n)`, `Rename`, `ResetName`, `OpenInNewWindow`, `Stop`, `TogglePin`, `LeaveList` |
| `switcher` | `ShowHere` (S6) |
| `terminal` | `SendKeystroke`, `Copy`, `Paste`, `Find`, `FindNext`, `FindPrevious`, `CloseSearch`, `ScrollPageUp`, `ScrollPageDown`, `ScrollToTop`, `ScrollToBottom` |
| `voice` | `Dictate`, `Cancel` ([voice.md](voice.md)) |
| `appearance` | `SelectTheme { name }`, `SelectModeSystem`, `SelectModeLight`, `SelectModeDark` |
| `settings`, `keymap`, `daemon` | `OpenFile` |

`SelectMode` — три команды, а не одна со слотом (отхождение X4 архива: в слот
перевода слово не подставляется).

## Палитра и темы

**C11. Палитра** (спека K12). `ctrl-shift-p` / `cmd-shift-p`; `Command` из
gpui-component. Строка — имя команды и её клавиша; нечёткий поиск по имени и
идентификатору; недоступная команда приглушена с причиной. `Enter` выполняет,
`Esc` сначала чистит запрос.

**C12. Темы** (спека T12, F7 архива). 36 тем gpui-component в бинарнике;
меню Appearance в верхней полосе окна (системного заголовка с меню на Linux у
GPUI нет) и команды палитры. Режим System / Light / Dark отдельным
подменю, галочка — только у действительно показанной темы. Выбор именованной
темы сохраняет её и включает соответствующий режим одной правкой
`settings.json`, выбор режима пишет `appearance.mode`. Это единственные записи
окна в файл настроек — правкой CST с сохранением комментариев.

## Приёмка

1. Первый запуск без файлов — умолчания, схемы записаны.
2. В `settings.json` синтаксическая ошибка — последняя корректная
   конфигурация, проблема с местом; исправить — применилось без перезапуска.
3. Удалить `keymap.json` — умолчания без перезапуска.
4. `workspace::SplitRigth` и `not-a-key` в `keymap.json` — две проблемы с
   местом и подсказкой, остальные строки работают.
5. `["terminal::SendKeystroke", "ctrl-shift-t"]` в `Terminal` — `ctrl-shift-t`
   уходит в pty; удалить строку — снова новая вкладка.
6. `ctrl-c`, `ctrl-d`, `ctrl-r`, `ctrl-a`, `ctrl-w` в терминале доходят до
   оболочки.
7. Загрузчик с платформой macOS на Linux грузит `default-macos.json` без
   ошибок.
8. Палитра: `ctrl-shift-p`, «split» — две команды с клавишами, `Enter` делит
   панель.
9. Сменить тему из меню — одна галочка, комментарии в `settings.json` целы.
10. `daemon.json` с другим `shell` — новые сессии в нём, живые не тронуты.

## Из архива

| откуда | берём |
|---|---|
| `crates/molf-settings` | загрузку, слои, происхождение, вотч, схемы, атомарную запись, пути; `edit.rs` — только для записи темы |
| `crates/molf-keymap` | `load.rs`, `registry.rs`, `context.rs`, `install.rs`, `keystroke.rs`, `schema.rs`, `file.rs`, тесты; умолчания `keymaps/*.json` урезать до команд C10 |
| `crates/molf/src/gui/palette.rs`, `config.rs`, `appearance.rs`, `look.rs` | палитру, перечитку файлов, меню тем |
| `docs/implementation/subsystems/settings-keymap.md` | принятые там решения и найденные ловушки |
| `research/keymap/spike/tools/` | `occupied.sh`, `clash.py` — если набор умолчаний пересматривается |
