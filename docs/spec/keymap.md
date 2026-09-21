# Клавиши

Работа с агентами — это работа руками на клавиатуре (W15). Всё, что делается
мышью, делается и с клавиатуры; всё, что объявлено, принадлежит приложению;
всё остальное доходит до программы во вкладке нетронутым.

Источники: [`research/keymap`](../../research/keymap/) (загрузчик, слои,
замеры занятости клавиш), D6, D9, D14; умолчания из
`research/assembly/spike/crates/molf/keymaps/`; ответы владельца 2026-09-02:
умолчания для вкладок и панелей — как у GNOME Terminal и kitty, палитра и
окно биндов — в v1.

## Файлы и слои

**K1. keymap.json — JSONC-объект** — закреплено форматом D60/S6.
`$schema` и `bindings` находятся в одном объекте; bindings — массив секций.
Пример (имена команды/контекста — English):

```json
{
  "$schema": "./schemas/keymap.json",
  "bindings": [
    { "context": "Terminal", "bindings": { "ctrl-shift-c": "terminal::Copy" } }
  ]
}
```
Секция без context действует везде; значение — имя, [имя, аргумент] или null
для отвязки. Нельзя добавить свойство $schema в корневой массив. Старый формат
исследования не является уже выпущенным продуктовым форматом для миграции.

**K2. Четыре слоя** — закреплено (D9, `research/keymap`, пп. 3.4, 9, 10):

1. `default.json` — общие умолчания, в бинарнике;
2. `default-linux.json` или `default-macos.json` — платформенные, в бинарнике;
   **платформа — параметр загрузчика, не `cfg!`**, чтобы оба набора
   проверялись тестами на одной машине;
3. просьбы плагинов из манифестов — следующая итерация, сейчас слой пуст;
4. `keymap.json` пользователя.

Более поздний слой сильнее. Переопределение из интерфейса — строка в слое 4;
сброс **удаляет** эту строку, умолчания в бинарнике не переписываются
никогда. У каждого биндинга виден источник: «platform default», «plugin
`<id>`», «your keymap.json» — на этом стоит окно биндов (K13).

**K3. Перезагрузка на лету** — допущение: `keymap.json` под тем же вотчем,
что настройки (S11); правка перечитывает все четыре слоя (0.05 мс) и
переустанавливает биндинги приложения. Библиотечные биндинги gpui-component
(`tab`, `shift-tab`, `ctrl-c` на корне, клавиши поля ввода) **не очищаются**
— иначе поле ввода мертво (D14); наши добавляются поверх, и более глубокий
контекст побеждает.

**K4. Ошибка знает своё место** — закреплено (`research/keymap`, п. 5.3):
разбор через синтаксическое дерево, у любой проблемы файл, строка и колонка,
у незнакомой команды подсказка «did you mean»; битая строка не мешает
остальным. Проблемы идут в тот же счётчик строки состояния, что у настроек
(S7).

## Политика

**K5. molf-first, защита — скупость умолчаний** — закреплено (D6, D9). Всё,
что объявлено в keymap, принадлежит приложению везде, включая фокус в
терминале; всё необъявленное keymap не трогает, и оно доходит до pty само —
GPUI матчит биндинги раньше обработчика клавиш вкладки. Отсюда:

- умолчания живут в зоне `ctrl-shift-*` на Linux и `cmd-*` на macOS; в
  обычном режиме терминала `ctrl-shift-t` неотличим от `ctrl-t`, поэтому
  программа в pty этих сочетаний не получала бы и так;
- исключения из зоны, принятые владельцем ради привычки GNOME Terminal и
  kitty: `ctrl-pageup`/`ctrl-pagedown` (вкладки) и `alt-1..9` (вкладка по
  номеру); цена названа честно — vim внутри теряет `ctrl-pageup`, readline
  теряет `alt-цифра` как числовой аргумент, и D6 остаётся «под пересмотр на
  реальных сценариях»;
- аккорды на префиксах, которые использует оболочка (`ctrl-k …`,
  `ctrl-a …`, `ctrl-x …`), в умолчаниях **запрещены**: удержание префикса
  убивает `kill-line`;
- клавишу возвращают терминалу строкой `["terminal::SendKeystroke", "ctrl-shift-c"]`
  в контексте `Terminal`, или отбирают у него строкой в любом контексте.

Хост не знает и не может узнать, ждёт ли программа в pty эту клавишу
(kitty keyboard protocol различает `ctrl-shift-*`); единственная защита —
длина файлов умолчаний. Рубильник `terminal-first` и уведомление о перехвате
(orca) — отложены до того дня, когда умолчаний станет заметно больше.

## Контексты

**K6.** Контекст — имя на пути фокуса; секция действует, когда фокус внутри
элемента с этим именем (`research/keymap`, п. 6: каждая вкладка — отдельный
фокусируемый узел со своим контекстом).

| контекст | где |
|---|---|
| `Dragging` | временный фокус окна при перетаскивании вкладки или строки сессии (D76) |
| `Terminal` | сетка терминала под фокусом |
| `SearchBar` | поле поиска над терминалом (T8) |
| `ProjectsList` | курсор в списке проектов (P18) |
| `SessionSwitcher` | переключатель сессий (P20) |
| `CommandPalette` | палитра (K12) |
| `NewProjectDialog` | диалог «New project…» (P1) |
| `SettingsWindow` | окно настроек (S14) |
| `KeymapWindow` | окно биндов (K13) |
| `Viewer` / `GitPanel` / `FilesPanel` | просмотрщик, список Git и дерево Files; ввод не уходит в соседний терминал |
| `GitChanges` | список изменений внутри GitPanel; клавиши выделения не действуют в поле commit |
| `PluginPanel` | фаза 2: поверхность расширения |

`os == linux` / `os == macos` в предикате контекста доступны (GPUI кладёт
`os` в контекст) — для точечных правок в пользовательском файле, не для
умолчаний.

## Умолчания

**K7. Общий слой `default.json`** — закреплено (сборка) плюс допущения,
помеченные †:

| контекст | клавиша | команда |
|---|---|---|
| `Dragging` | `escape` | `workspace::CancelDrag` — отмена жеста и возврат прежнего фокуса (D76) |
| `Terminal` | `tab`, `shift-tab`, `ctrl-c` | `terminal::SendKeystroke` с той же клавишей — библиотека вешает их на корень окна, терминалу они нужны байтами |
| `Terminal` | `shift-pageup` / `shift-pagedown` † | `terminal::ScrollPageUp` / `ScrollPageDown` |
| `Terminal` | `shift-home` / `shift-end` † | `terminal::ScrollToTop` / `ScrollToBottom` |
| `SearchBar` | `enter` / `shift-enter` / `escape` † | `terminal::FindNext` / `FindPrevious` / `CloseSearch` |
| `ProjectsList` | `up` / `down` | `projects::SelectPrevious` / `SelectNext` |
| `ProjectsList` | `left` / `right` | `projects::Collapse` / `Expand` |
| `ProjectsList` | `enter` | `projects::Activate` |
| `ProjectsList` | `f2` | `projects::Rename` |
| `ProjectsList` | `delete` | `projects::Close` |
| `ProjectsList` | `escape` | `projects::LeaveList` |
| `SessionSwitcher` | `secondary-enter` | `projects::BringSelected` |
| `NewProjectDialog` | `enter` | `projects::ConfirmDialog` |
| `KeymapWindow` | `escape` † | `keymap::CancelRecording` |
| `GitPanel > GitChanges` | `shift-up` / `shift-down` † | `git::ExtendPrevious` / `ExtendNext` |
| `GitPanel > GitChanges` | `ctrl-up` / `ctrl-down` † | `git::FocusPrevious` / `FocusNext` |
| `GitPanel > GitChanges` | `space` † | `git::ToggleSelection` |
| `GitPanel > GitChanges` | `up` / `down` † | `git::SelectPrevious` / `SelectNext` |
| `GitPanel > GitChanges` | `enter` / `alt-enter` † | `git::OpenDiff` / `OpenFile` |

**K8. Linux (`default-linux.json`; Windows, если появится, — тот же файл).**
Закреплено сборкой и ответами владельца; † — допущение спеки.

| клавиша | команда | контекст |
|---|---|---|
| `ctrl-shift-t` | `workspace::NewTerminal` | везде; в `ProjectsList` — `projects::NewTerminalAtCursor` |
| `ctrl-enter` | `git::Commit` | только `GitPanel`, включая поле сообщения (уточнение интерфейса 2026-09-20) |
| `ctrl-shift-w` | `workspace::CloseTab` | |
| `ctrl-w` | `workspace::CloseTab` | только `Viewer`, `SettingsWindow`, `KeymapWindow`; в терминале остаётся оболочке (уточнение владельца 2026-09-20) |
| `ctrl-shift-d` / `ctrl-shift-e` | `workspace::SplitRight` / `SplitDown` | |
| `ctrl-shift-n` | `workspace::DetachTab` | в окне с одной вкладкой — вернуть, откуда взяли (W22) |
| `ctrl-pageup` / `ctrl-pagedown` | `workspace::PreviousTab` / `NextTab` | |
| `ctrl-shift-pageup` / `ctrl-shift-pagedown` | `workspace::MoveTabLeft` / `MoveTabRight` | |
| `alt-1` … `alt-9` | `["workspace::ActivateTab", N]`; `alt-9` — последняя † | |
| `ctrl-shift-up/down/left/right` | `workspace::FocusPane { dir }` | по геометрии, не по дереву (W14) |
| `ctrl-shift-alt-up/down/left/right` | `workspace::MoveTabToPane { dir }` | |
| `ctrl-shift-p` | `workspace::CommandPalette` † | в сборке здесь был переключатель; палитра теперь в v1, привычка Ghostty и VS Code важнее |
| `ctrl-shift-space` | `workspace::SwitchSession` † | |
| `ctrl-shift-o` | `workspace::NewProject` | |
| `ctrl-shift-m` | `projects::MoveSession` | |
| `ctrl-shift-b` | `workspace::FocusProjects` | из списка — спрятать и вернуться в терминал |
| `ctrl-shift-g` | `workspace::ToggleGit` | |
| `ctrl-shift-j` | `workspace::ToggleBottomDock` | |
| `ctrl-shift-c` / `ctrl-shift-v` | `terminal::Copy` / `Paste` | `Terminal` |
| `ctrl-shift-f` | `terminal::Find` | `Terminal`, `SearchBar`; в `Viewer` — `viewer::Find` |
| `ctrl-,` | `settings::Open` † | как у Ghostty и VS Code; в обычном режиме pty получил бы просто `,` |
| `ctrl-shift-q` | `workspace::Quit` | закрыть окна, сессии живут (DM5) |

`workspace::QuitAndStopSessions`, `keymap::Open`, `settings::OpenFile`,
`keymap::OpenFile` клавиши по умолчанию не имеют — они в палитре.

**K9. macOS (`default-macos.json`).** `cmd` в терминале свободен, и аккорды
следуют iTerm2.

| клавиша | команда |
|---|---|
| `cmd-t` | `workspace::NewTerminal`; в `ProjectsList` — `projects::NewTerminalAtCursor` |
| `cmd-enter` | `git::Commit` (в `GitPanel`, включая поле сообщения) |
| `cmd-w` | `workspace::CloseTab` |
| `cmd-d` / `cmd-shift-d` | `workspace::SplitRight` / `SplitDown` |
| `cmd-shift-n` | `workspace::DetachTab` |
| `cmd-shift-[` / `cmd-shift-]` | `workspace::PreviousTab` / `NextTab` |
| `cmd-shift-left` / `cmd-shift-right` † | `workspace::MoveTabLeft` / `MoveTabRight` |
| `cmd-1` … `cmd-9` | `["workspace::ActivateTab", N]` |
| `cmd-alt-up/down/left/right` | `workspace::FocusPane { dir }` |
| `cmd-alt-shift-up/down/left/right` | `workspace::MoveTabToPane { dir }` |
| `cmd-shift-p` | `workspace::CommandPalette` |
| `cmd-p` | `workspace::SwitchSession` |
| `cmd-o` | `workspace::NewProject` |
| `cmd-shift-m` | `projects::MoveSession` |
| `cmd-b` | `workspace::FocusProjects` |
| `cmd-g` | `workspace::ToggleGit` |
| `cmd-j` | `workspace::ToggleBottomDock` |
| `cmd-c` / `cmd-v` | `terminal::Copy` / `Paste` |
| `cmd-f` | `terminal::Find` в Terminal, `viewer::Find` в Viewer |
| `cmd-,` | `settings::Open` |
| `cmd-q` | `workspace::Quit` |

Оба платформенных файла грузятся и проверяются тестами на одной машине
(K2); macOS-набор непроверен живьём (A, «Платформы»).

## Команды

**K10. Реестр команд и их имена** — закреплено (`research/keymap`, п. 7.4;
правило 2 в [`i18n.md`](i18n.md)): у каждой команды есть человеческое имя,
и оно **объявляется вместе с действием** ключом каталога строк
(`cmd-workspace-split-right = Split right`), а не выводится из
идентификатора. Реестр действий GPUI статический, поэтому схема `keymap.json`
и палитра строятся из него при сборке плюс из манифестов плагинов при
загрузке.

Команды первой версии (имена — ключи каталога, L7):

| пространство | команды |
|---|---|
| `workspace` | `NewTerminal`, `CloseWindow`, `CloseTab`, `CancelDrag`, `SplitRight`, `SplitDown`, `DetachTab`, `MoveTabToWindow { tab, window }`, `NextTab`, `PreviousTab`, `MoveTabLeft`, `MoveTabRight`, `ActivateTab(n)`, `FocusPane { dir }`, `MoveTabToPane { dir }`, `ToggleProjects`, `FocusProjects`, `NewProject`, `ToggleGit`, `ToggleFiles`, `FocusFiles`, `ToggleLeftDock`, `ToggleRightDock`, `ToggleBottomDock`, `CommandPalette`, `SwitchSession`, `OpenWindow`, `Quit`, `QuitAndStopSessions` |
| `projects` | `SelectNext`, `SelectPrevious`, `Collapse`, `Expand`, `Activate`, `Rename`, `Close`, `LeaveList`, `NewTerminalAtCursor`, `MoveSession`, `BringSelected`, `ConfirmDialog`; с параметром сессии — `RenameSession`, `NewProjectFromSession`, `BringHere`, `OpenInNewWindow`, `CloseSession`; с параметром проекта — `RenameProject`, `RemoveProject`, `CloseAllSessions`, `OpenFolder` |
| `terminal` | `SendKeystroke(keystroke)`, `Copy`, `Paste`, `Find`, `FindNext`, `FindPrevious`, `CloseSearch`, `ScrollPageUp`, `ScrollPageDown`, `ScrollToTop`, `ScrollToBottom`, `ClearScrollback` †, `RestartSession` |
| `appearance` | `SelectTheme { name }`, `SelectMode { mode }` |
| `settings` | `Open`, `OpenFile` |
| `keymap` | `Open`, `OpenFile`, `CancelRecording` |
| `git` | `SelectNext`, `SelectPrevious`, `ExtendNext`, `ExtendPrevious`, `FocusNext`, `FocusPrevious`, `ToggleSelection`, `OpenDiff`, `OpenFile`, `Stage`, `Unstage`, `Commit`, `Refresh`, `PinRepository`; цель/версия по G4 |
| `files` | `OpenFolder`, `SelectNext`, `SelectPrevious`, `Expand`, `Collapse`, `Open`, `OpenInSplit`, `RevealActiveFile`, `Refresh`; цель — root/path V11/V12 |
| `viewer` | `Find`, `FindNext`, `FindPrevious`, `NextChange`, `PreviousChange`, `ShowSource`, `ShowPreview`, `OpenLink`, `SelectLanguage`; доступность зависит от типа V |
| `plugin` (фаза 2) | `Run { plugin, command }` — манифестные команды; `RunAction { plugin, surface, part, action }` — динамические действия в контексте фокуса (K11) |

**Допущение UX G7 (проверено `git-ui`, 2026-09-20):** Up/Down выбирают
строку вместе с секцией Staged/Changes; Enter открывает её diff, Alt+Enter —
рабочий файл. Бинды находятся в общем слое и переназначаются обычным способом.

**Допущение D63:** в `FilesPanel` Up/Down выбирают строку, Right/Left
раскрывают/сворачивают ветку (у листа — переход к родителю), Enter открывает
выбранный файл. Остальные действия доступны через палитру/меню и назначаемые
бинды; отдельный глобальный хоткей Files пока не закреплён. Строки команд
и меню объявляются в каталогах L, не выводятся из имени команды.

Параметризованные команды в файле пишутся массивом:
`["workspace::ActivateTab", 3]`, `["terminal::SendKeystroke", "ctrl-shift-c"]`.

**K11. Команды плагинов** — фаза 2 (D59). Манифест даёт стабильные имена,
подписи из каталога и контекст. Пользовательский слой сильнее всех;
расширение не отбирает занятый бинд ядра. Конфликт расширений показывается,
не разрешается случайным порядком загрузки. Выключение убирает вклад расширения,
но сохраняет пользовательскую привязку как недоступную. Конкретный API действий
строится вместе с PL; большой динамический registry D54 не обязателен заранее.

**K12. Палитра — в v1** — закреплено (ответ владельца). `Command` из
gpui-component; строка — имя команды (K10), клавиша с источником, для
команды плагина — имя плагина рядом. Поиск нечёткий по имени и
идентификатору. Недоступные команды остаются в списке приглушёнными с
причиной: возможности нет у демона (PR5), панель не открыта, нет активной
сессии. Недавно выполненные — сверху — допущение. `Enter` выполняет и
закрывает; `Esc` сначала очищает запрос, потом закрывает (так устроен
`Command`, оставлено).

## Окно биндов

**K13. Окно биндов — в v1** — закреплено (ответ владельца). Начальный вид — допущение UX2 для проверки владельцем; поведение:

- открывается `keymap::Open`; строки — все команды из K10; команды
  установленных плагинов добавятся в фазе 2; колонки: имя, идентификатор, клавиша, контекст,
  источник («platform default», «plugin `<id>`», «your keymap.json»);
- поиск по имени, идентификатору и клавише;
- переназначение — клик по клавише, запись нажатия (`keymap::CancelRecording`
  по `escape`), запись строкой в `keymap.json` через CST (`edit::rebind`);
  отвязка — `null` (`edit::unbind`); сброс — удаление строки (`edit::reset`);
- **детектор конфликтов** — требование спеки, в исследовании его не было:
  при записи и при загрузке файла две привязки одной клавиши в одном
  контексте (с учётом того, что более глубокий контекст побеждает
  правомерно, а равные — нет) помечаются в окне и считаются проблемой
  (K4); дубликат из пользовательского файла побеждает, как и сейчас, но
  человек об этом узнаёт;
- ссылка «Open keymap.json» (`keymap::OpenFile`) — как `settings::OpenFile`;
- проблемы файла (K4) видны в окне с местом.

## Что берём из research, что нет

| откуда | берём | не берём |
|---|---|---|
| `keymap/spike/core/src/file.rs` | загрузчик слоёв, `Platform` как параметр, `Problem` с местом, did-you-mean | — |
| `keymap/spike/core/src/commands.rs` | реестр ядра, Source; plugin_wishes следующей итерацией | новый формат корневого объекта задаёт K1 |
| `keymap/spike/core/src/edit.rs` | `rebind`, `unbind`, `reset` через CST | — |
| `keymap/spike/core/src/schema.rs` | схема `keymap.json` из реестра | — |
| `keymap/spike/tools/` | `occupied.sh`, `clash.py` — как инструмент пересмотра D6 | — |
| `assembly/spike/crates/molf/keymaps/*.json` | как основа K7–K9 | `ctrl-shift-p` = переключатель |
| `assembly/spike/crates/molf/src/actions.rs`, `keys.rs` | объявления действий, установка биндингов поверх библиотечных | кодирование клавиш в pty — теперь в демоне (PR12) |

## Приёмка

1. `ctrl-c`, `ctrl-d`, `ctrl-r`, `ctrl-a`, `ctrl-w` с фокусом в терминале
   доходят до оболочки; `ctrl-shift-t` открывает вкладку, а оболочка ничего не
   получает.
2. `["terminal::SendKeystroke", "ctrl-shift-t"]` в пользовательском файле →
   `ctrl-shift-t` уходит в pty как `ctrl-t` в legacy keyboard mode; kitty enhanced mode проверяется отдельно. Удаление строки возвращает
   умолчание без перезапуска.
3. Файл с `workspace::SplitRigth` и `not-a-key` → две проблемы с местами и
   подсказкой, остальные строки работают.
4. Загрузчик с `Platform::MacOs` на Linux-машине грузит `default-macos.json`
   без ошибок; тест проверяет оба набора.
5. **Следующая итерация:** плагин просит `ctrl-shift-g` → она остаётся у `workspace::ToggleGit`;
   просит `ctrl-shift-y` → получает; пользователь переназначает `ctrl-shift-y`
   на своё → плагин её теряет, в окне биндов источник «your keymap.json».
6. Палитра: `ctrl-shift-p`, набрать «split» → две команды с клавишами;
   `Enter` делит панель. Команда демона без возможности — приглушена с
   причиной.
7. Окно биндов: переназначить `Split right` на `ctrl-shift-x` → строка в
   `keymap.json`, комментарии целы; назначить `ctrl-shift-x` второй команде в
   том же контексте → конфликт показан; «Reset» удалил строку.
8. `alt-3` → третья вкладка; `ctrl-shift-right` в двух панелях рядом → фокус
   в правой; `ctrl-shift-alt-right` → вкладка переехала в правую.

## Открыто

1. **Аккорд, у которого отобрали префикс** (`research/keymap`, п. 7.1) — в
   умолчаниях аккордов нет, поведение GPUI при `replay_prefix` не щупали.
2. **Набор умолчаний под пересмотр** (D6): `ctrl-pageup` и `alt-цифры` вне
   зоны — первые кандидаты, если пользователи vim пожалуются.
3. **kitty keyboard protocol**: приложение внутри, включившее его, теряет наши
   `ctrl-shift-*`; уведомление о перехвате — когда умолчаний станет больше.
