# macOS: нативное приложение

**Состояние:** решено владельцем 2026-09-29 (D174, D175), сделано по шаг 6. Окно Mac — приложение
SwiftUI/AppKit `apple/Mac` над ядром телефона; окно GPUI остаётся Linux.
Макет — холст «molf — дизайн интерфейса (3)», доски macOS.

Сделано 2026-09-29:

1. ~~**Ядро достаёт до своего демона.**~~ `Core::connect_local` — хост
   `local`: unix-сокет, запуск `molf-daemon --daemon <папки>` когда
   сокет молчит и не после остановки по просьбе (PR16), место окна
   `RegisterGui`. Тест `crates/molf-mobile/tests/local.rs`.
2. ~~**Один проект Apple.**~~ `ios/` → `apple/`: `iOS`, `Mac`, `Shared`,
   цели `molf-ios` и `molf-mac`; `core.sh` собирает ядро и для
   `aarch64-apple-darwin`; `daemon.sh` кладёт `molf-daemon` и
   `molf-hook` в бандл и подписывает их.
3. ~~**Окно.**~~ Боковая панель Pinned/Sessions с состоянием и «Not open»,
   контекстное меню (Rename, Pin, Reset Name, Bring Here, Open in New Tab,
   Stop Session); терминал — `TerminalView` (NSView: копия экрана ядра,
   клавиши и IME через `NSTextInputClient`, прокрутка трекпадом, выделение
   щелчком, двойным и тройным, ⌘C/⌘V); вкладки NSWindow, ⌘T, ⌘N, сплит
   ⌘D и ⇧⌘D с заголовками панелей и перетаскиваемой границей, ⌘W —
   панель (закреплённая прячется, незакреплённая закрывается с вопросом
   Pin & Hide / Stop), раскладка вкладок сохраняется и возвращается при
   запуске. Цвета новой сессии — Ayu, как тема окна GPUI по умолчанию.
   Вкладка называется заголовком терминала сфокусированной панели, как у
   Ghostty, и несёт значок состояния агента рядом с ⌘N; экран рисует
   общий с iPhone `Painter` построчно (D178).

4. ~~**Паритет терминала.**~~ Поиск (⌘F, ⌘G, ⇧⌘G) с полосой поиска и
   отметками совпадений — ответ демона идёт в очереди хоста после экрана,
   на который он прокрутил; ссылки по ⌘-щелчку (`link_at`); мышь программы
   (нажатия, перетаскивание, движение; Shift забирает мышь); звонок —
   вспышка; мигание курсора; вопрос о вставке нескольких строк; Option —
   через движок (`option_as_alt`); тема и шрифт из `settings.json` через
   слияние ядра и таблицу `apple/Mac/Themes.json`, которую выводит тест
   `the_mac_window_carries_every_theme_s_terminal_colours` из тем GPUI;
   ⌘+ / ⌘− / ⌘0.
5. ~~**Остальное окно.**~~ Палитра (⌘K, ⇧⌘P) с нечётким поиском GPUI;
   Settings — Appearance, Terminal, Notifications, Sessions, Dictation,
   Remote Access, правка через CST ядра; лист Pair a Phone с QR;
   уведомления с Yes/Show; `MenuBarExtra` и бейдж Dock; диктовка с
   капсулой и ⌃Q; `molf <папка>` открывает вкладку (`take_opened`);
   заметки внизу окна.
6. ~~**Замена.**~~ `cargo xtask app` собирает `molf-mac`; `molf [DIR]` на
   macOS открывает приложение; `status_item.rs` удалён.

Впереди:

7. **Остатки паритета.** Панели Settings Keyboard, Microphone, Agents,
   Background; Retry / Choose Folder для сессии, чья папка пропала
   (`RestartSession`); значок проблем конфигурации (`Problems`); меню из
   `keymap.json`; ширина боковой панели и доли сплитов в `tabs.json`.
8. **Живая проверка на месте.** Диктовка вживую (на этой машине
   `voice.enabled` выключен), спаривание телефона с включённой сетью,
   уведомление агента с Yes.

Не начато: `nix build` на darwin (пакет объявлен `platforms.linux`);
нотаризация — нужен Developer ID, на машине только Apple Development.
