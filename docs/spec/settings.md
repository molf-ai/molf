# Настройки, клавиши, палитра

Три файла JSONC со схемами, у каждого один владелец. Окон настроек и биндов
нет: файлы правятся руками и перечитываются на лету.

## Файлы

**C1. Владельцы** (архив S1). `settings.json` и `keymap.json` читает окно,
`daemon.json` — демон. Окно не присылает свой конфиг демону при подключении.

**C2. Умолчания и слои** (архив S2–S5). Умолчания — встроенный JSONC на
каждый файл; отсутствующий файл — умолчания, не ошибка. Слои defaults → user:
объекты сливаются, массивы заменяются. Неизвестные ключи сохраняются. Схемы
пишутся рядом (`schemas/`) при изменении.

**C3. Ошибка знает своё место** (архив S7, K4). Битый файл не применяется
целиком — остаётся последняя корректная конфигурация; неверный ключ — только
он. Проблема показывается с файлом, строкой и колонкой, у незнакомой команды —
«did you mean». Показывается значком с числом проблем в верхней полосе окна, по клику —
список (решено 2026-09-26, D125: своей строки меню не будет). Каждый вид
проблемы — своё целое сообщение каталога, текст разборщика — только
непереведённой подробностью (D91). Проблемы файла состояния демона
показываются тем же значком (PR6).

**C4. Перечитка на лету** (архив S11, K3). Вотч каталога, а не inode;
удаление файла — переход к умолчаниям; сохранение через rename не теряет
следующие события. После события — 100 мс тишины (не дольше секунды подряд)
и перечитка; без событий поток спит, ничего не тикает (D112). Тема, шрифт,
клавиши, `tray` — сразу; `shell`, `shell_integration` и `option_as_alt` —
для новых сессий; `scrollback` — без сброса живых терминалов.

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
  "agent": { "notify": "done" }
}
```

`daemon.json`:

```jsonc
{
  "$schema": "./schemas/daemon.json",
  "idle_exit_seconds": 1,
  "tray": true,
  "terminal": { "shell": null, "scrollback": 10000, "shell_integration": true,
                "option_as_alt": false },   // macOS only: true, "left", "right" — Option как Alt (D133)
  "sessions": { "names_from_prompt": true, "names_from_agent": true },
  "voice": { "enabled": false, "provider": "gemini", "mode": "smart", "languages": [], "vocabulary": [],
             "gemini": { "api_key": null, "model": "gemini-3.5-transcribe" } },
  "remote": { "enabled": false, "iroh": true, "listen": [] },
  "mobile": { "extra_keys": [["esc", "/", { "key": "-", "popup": "|" }, "home", "up", "end", "pgup"],
                             ["tab", "ctrl", "alt", "left", "down", "right", "pgdn"]] }
}
```

Форма и числа — допущения; значение каждого ключа описано там, где он
действует ([terminal.md](terminal.md#настройки-терминала),
[sessions.md](sessions.md), [windowing.md](windowing.md#окна),
[voice.md](voice.md#настройки), [tray.md](tray.md#настройки),
[mobile.md](mobile.md) — `remote` и `mobile`, решено D126).

## Клавиши

**C6. `keymap.json`** (архив K1). Объект с `$schema` и массивом `bindings`;
секция без `context` действует везде; значение — имя команды, `[имя,
аргумент]` или `null` для отвязки.

**C7. Слои** (архив K2). `default.json` → `default-linux.json` /
`default-macos.json` → `keymap.json` пользователя. Платформа — параметр
загрузчика, оба набора проверяются тестами на одной машине.

**C8. molf-first, скупые умолчания** (архив K5). Объявленное в keymap
принадлежит приложению и в терминале; необъявленное доходит до pty.
Умолчания — в зоне `ctrl-shift-*` на Linux и `cmd-*` на macOS; исключения ради
привычки GNOME Terminal и kitty — `ctrl-pageup/pagedown` и `alt-1..9`;
по просьбе владельца — `ctrl-1..5` на строки списка сессий (D109, только
Linux: на macOS `ctrl-цифра` занята Mission Control, там не привязаны). В контексте `Terminal` у программы забраны ещё `ctrl-q` (диктовка,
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
рядом с действием (архив K10):

| пространство | команды |
|---|---|
| `workspace` | из [windowing.md](windowing.md#клавиатура), плюс `CommandPalette`, `SwitchSession`, `NewWindow`, `ClearNotifications` (D155) |
| `sessions` | `SelectNext`, `SelectPrevious`, `Show`, `ShowNth(n)`, `Rename`, `ResetName`, `OpenInNewWindow`, `Stop`, `TogglePin`, `LeaveList` |
| `switcher` | `ShowHere` (S6) |
| `terminal` | `SendKeystroke`, `Copy`, `Paste`, `Find`, `FindNext`, `FindPrevious`, `CloseSearch`, `ScrollPageUp`, `ScrollPageDown`, `ScrollToTop`, `ScrollToBottom` |
| `voice` | `Dictate`, `Cancel` ([voice.md](voice.md)) |
| `appearance` | `SelectTheme { name }`, `SelectModeSystem`, `SelectModeLight`, `SelectModeDark` |
| `settings`, `keymap`, `daemon` | `OpenFile` |
| `daemon` | `PairPhone`, `PairedDevices` ([mobile.md](mobile.md) MB4) |

`SelectMode` — три команды, а не одна со слотом (отхождение X4 архива: в слот
перевода слово не подставляется).

## Палитра и темы

**C11. Палитра** (архив K12, D171). Одна панель, как Spotlight, для сессий и
команд: `ctrl-shift-p` / `cmd-shift-p` открывает её на командах,
`workspace::SwitchSession` (S6) — на сессиях; `Command` из gpui-component с
двумя группами, Sessions и Commands. Строка команды — имя и клавиша (на Mac
значками, `⇧⌘D`); нечёткий поиск по имени и идентификатору; недоступная
команда приглушена с причиной. Без поиска команды идут сначала недавние,
потом в порядке реестра. `Enter` выполняет, `Esc` сначала чистит запрос.

**C12. Темы** (архив T12, F7 архива). Тема красит терминал; окно вокруг —
системные серые macOS своего вида (D170). По умолчанию Ayu Dark и Aurora
Light, как у iPhone. 36 тем gpui-component в бинарнике; на macOS режим — в
меню View строки меню (W13), везде — команды палитры; на Linux строки меню
нет (D125). Режим System / Light / Dark отдельным
подменю, галочка — только у действительно показанной темы. Выбор именованной
темы сохраняет её и включает соответствующий режим одной правкой
`settings.json`, выбор режима пишет `appearance.mode`. Это единственные записи
окна в файл настроек — правкой CST с сохранением комментариев.

Своя тема (D182) — `appearance.custom`: строки конфига Ghostty как есть
(`background`, `foreground`, `cursor-color`, `cursor-text`, `palette = N=#…`,
`selection-background`, `selection-foreground`; прочие ключи пропускаются).
Выбирается именем «Custom» в `appearance.light` или `appearance.dark`.
Без `background` и `foreground` или с цветом не в `#rrggbb` ключ
отвергается целиком и держит прежнее значение (S7). Недостающие цвета
палитры — из Ayu Dark или Aurora Light по яркости фона.

## Окно Settings

**C14. Окно Settings** (D172). `app::Settings` (`⌘,`, меню molf, значок в
строке меню) открывает одно окно по доске макета, как System Settings:
слева плавающая панель с поиском по названиям и двумя разделами, справа
панель с заголовком, стрелками назад и вперёд и карточками строк.

- **This Mac** — `settings.json`: Appearance (режим, тёмная и светлая
  темы), Terminal (шрифт — Lilex и установленные моноширинные, размер,
  форма курсора, звонок, вопрос о вставке нескольких строк), Notifications
  (когда уведомлять — S11 — и по агенту отдельно), Keyboard (клавиши
  главных команд, как они привязаны сейчас), Microphone (вход системы).
- **Daemon** — `daemon.json`, который демон перечитывает сам: Sessions
  (оболочка новых сессий — login или из `/etc/shells`, история), Agents
  (имена из первого запроса и от агента; агенты, что работают сейчас),
  Dictation (вкл., модель, ключ Google — «Change…», чистка, языки и
  словарь — «Edit…» открывает файл), Remote Access (слушать сеть,
  интерфейсы с их адресами на этой машине, спаренные устройства с
  Revoke…, Pair a Phone…), Background (значок в строке меню — `tray`;
  когда демон уходит без работы).

Каждый переключатель пишет один ключ той же правкой CST, что сохраняет
комментарии (S8); окно своих значений не держит, `daemon.json` окно
читает и следит за ним (C1). Ещё нет: запись новой клавиши двойным
щелчком, выбор микрофона, уровень и проба, отключение слежения за
агентами, «найдено на этом Mac» от демона (план).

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
11. macOS: `alt-a` печатает `å`; `"option_as_alt": true` — в новой сессии
    `ESC a`; на Linux ключа нет ни в схеме, ни в умолчаниях.

Проверено (шаг 8). Слой 1: `molf-settings`
(`tests/acceptance.rs` — этот список в той части, что проверяется без окна)
и `molf-keymap`. Слой 2: переключатель — последние просмотренные первыми,
`secondary-enter` открывает здесь; раскладка macOS нажата на тестовой
платформе — `cmd-t`, `cmd-d`, `cmd-alt-←/→`, `cmd-2`, `cmd-w` ведут к тем же
действиям, а `ctrl-shift-t` с ней ничего не значит (2026-09-26). На Mac
владелец нажал `cmd-t` — работает; остальное там не нажималось. Зоны
`ctrl-shift-*` на Linux и `cmd-*` на macOS подтверждены владельцем
2026-09-26 как стандарт (Ghostty, kitty, GNOME Terminal, Konsole, терминал
VS Code): `ctrl-буква` на Linux принадлежит оболочке, `cmd` на Mac — pty не
видит. Вживую под Xvfb, по номерам приёмки:
схемы записаны рядом с настройками (1); сломанный `settings.json` — значок
проблем в верхней полосе, прежние значения живут, починка снимает значок
без перезапуска (2); удалённый `keymap.json` — снова умолчания (3);
неизвестная команда в keymap — проблема с «did you mean» (4);
`SendKeystroke` шлёт `^T`, `ctrl-c` доходит до программы (5); `ctrl-r`,
`ctrl-a`, `ctrl-w` и `ctrl-d` доходят до драйвера tty — `cat -v`:
перепечатка, стирание слова, конец ввода (6); палитра по «split» находит
оба деления и исполняет выбранное в фокус, откуда открыта (8); меню
Appearance — одна отметка у темы, комментарии в `settings.json` сохранены
(9); `shell` в `daemon.json` — новая сессия в `/bin/sh` без перезапуска
(10). Оговорки: меню Appearance — в верхней полосе окна, а не в системном
заголовке; нечёткий поиск «split» задевает и «Quit and stop all sessions»
(ниже по весу). Приёмка 7 — слой 1 `molf-keymap` (`tests/keymap.rs`,
`the_macos_layer_is_table_w11`) и слой 2 выше. Приёмка 11 (2026-09-26) —
слой 1: умолчания обеих платформ ложатся в типы, `option_as_alt` —
логическое или сторона, на Linux ключа нет в схеме
(`linux_has_no_option_as_alt_knob`); движок печатает символ раскладки,
пока Option не попросили быть Alt (`ghostty-vt`); вживую на Mac — ждёт
владельца.

## Из архива

| откуда | берём |
|---|---|
| `crates/molf-settings` | загрузку, слои, происхождение, вотч, схемы, атомарную запись, пути; `edit.rs` — только для записи темы |
| `crates/molf-keymap` | `load.rs`, `registry.rs`, `context.rs`, `install.rs`, `keystroke.rs`, `schema.rs`, `file.rs`, тесты; умолчания `keymaps/*.json` урезать до команд C10 |
| `crates/molf/src/gui/palette.rs`, `config.rs`, `appearance.rs`, `look.rs` | палитру, перечитку файлов, меню тем |
| `docs/implementation/subsystems/settings-keymap.md` | принятые там решения и найденные ловушки |
| `research/keymap/spike/tools/` | `occupied.sh`, `clash.py` — если набор умолчаний пересматривается |
