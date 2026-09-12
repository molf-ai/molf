# Настройки

Всё, что человек выбрал осознанно, живёт в одном текстовом файле, который
читается и правится руками, а приложение правит его так, чтобы рука этого не
заметила. Состояние (окна, вкладки, каталоги) сюда не попадает — оно в
[`state.md`](state.md).

Источники: [`research/settings`](../../research/settings/) (собрано и
измерено), D1, D2, D14; `research/assembly/spike/crates/molf/config/default.json`;
ответы владельца 2026-09-02: слой проекта — не в v1, окно настроек — в v1.

## Файлы и формат

**S1. `settings.json` в формате JSONC** — закреплено (D1). Комментарии
`//` и `/* */`, висячие запятые, первая строка —
`"$schema": "./schemas/settings.json"`. Лежит в каталоге настроек (A9):
`$XDG_CONFIG_HOME/molf/settings.json` на Linux,
`~/Library/Application Support/molf/settings.json` на macOS. Отсутствие файла
— не ошибка: слой просто не добавляется. Файл создаётся приложением только по
первой правке из интерфейса (S10) или командой `settings::OpenFile`, и тогда
в него пишется одна строка `$schema` и пустой объект.

**S2. Умолчания — файл в бинарнике, не значения в коде** — закреплено
(`research/settings`, п. 2.1). `Default::default()` у типа секции — последний
рубеж, а не источник умолчаний: умолчания лежат отдельным JSONC-файлом,
который можно показать человеку целиком, продиктовать в схему и сравнить с
его файлом. Каждый ключ v1 обязан быть в нём. Содержимое — S8.

**S3. Слои: умолчания → пользователь** — закреплено (ответ владельца).
Загрузчик принимает список слоёв произвольной длины и сливает их по порядку;
в v1 слоёв два. Слой проекта (`.molf/settings.json` в корне
зарегистрированного проекта) — **фаза 2**: сегодня нет ни одной настройки,
которая различалась бы по проектам, а у свободной сессии проекта нет вовсе.
Когда слой появится, он встанет между умолчаниями и пользователем? Нет —
**поверх пользователя**: проект описывает работу, а не человека
(`research/settings`, п. 2.2). Это записано здесь, чтобы порядок не
переизобрели.

**S4. Слияние по значениям, типизация на выходе** — закреплено
(`research/settings`, п. 1.2). Слои сливаются как JSON-деревья; объекты —
рекурсивно по ключам, **массивы заменяются целиком**, скаляры перекрываются.
Подсистема получает свою секцию типизированной, когда просит
(`section::<Terminal>("terminal")`). Следствие, ради которого это сделано:
настройки ядра и настройки плагина идут одним путём.

**S5. Провенанс** — закреплено: слияние ведёт запись «путь → слой» для
каждого листа; `source_of("terminal.font_size")` отвечает «умолчание» или
«ваш файл» без перечитывания файлов. На этом стоит окно настроек (S14).

**S6. Схема пишется на диск** — допущение, закрывает открытый пункт 3
исследования. При старте окна и при каждой смене набора установленных
плагинов приложение пишет `schemas/settings.json` рядом с `settings.json`:
схема ядра генерируется из типов секций (`schemars`), под `plugins.<id>`
вставляются схемы из манифестов установленных плагинов (PL14). Файл
перезаписывается атомарно и только при отличии содержимого. Ссылка
`$schema` относительная, поэтому переезд каталога настроек её не ломает.

## Ошибки в файле

**S7. Ошибка не роняет ничего, кроме себя** — закреплено (`research/settings`,
п. 4):

- синтаксическая ошибка → слой целиком не загружается, остальные слои
  работают; проблема несёт файл, строку и колонку (`jsonc-parser`);
- ошибка значения (`"font_size": "big"`) → ключ выбрасывается из слитого
  дерева и разбор секции повторяется (`serde_path_to_error` даёт путь);
  цикл ограничен числом ключей; остальные ключи секции живут; проблема несёт
  путь и слой;
- неизвестный ключ — не ошибка: он остаётся в дереве (плагин, которого
  сегодня нет, мог его оставить), схема подсветит его в редакторе.

Проблемы собираются в список; строка состояния показывает
`status-problems` со счётчиком (общий с клавишами, K4), клик открывает
список с местами. Позиция (строка) у ошибки значения — **допущение**:
берётся поиском пути в CST того слоя, откуда пришло значение; провенанс для
этого есть.

## Правка из интерфейса

**S8. Правка через CST, комментарии живут** — закреплено (`research/settings`,
п. 5.3). Любая правка из интерфейса — операция над синтаксическим деревом
того же `jsonc-parser` с фичей `cst`: значение меняется на месте, новый ключ
дописывается в нужный объект, комментарии, порядок ключей и отступы
сохраняются. 0.007 мс на правку — можно писать на каждое действие.

**S9. Всё, что двигается мышью, пишется сюда** — закреплено (D9,
`research/assembly`, п. 12): панель, перенесённая в другой док, → `docks.<panel>`;
тема из меню → `appearance.light` или `appearance.dark`; режим →
`appearance.mode`. Сброс к умолчанию **удаляет строку**, а не вписывает
умолчание обратно, иначе завтрашнее улучшенное умолчание до человека не
доедет (D9).

**S10.** Запись — атомарная (временный файл + `rename`), и вотч (S11)
обязан узнать свою запись по содержимому и не перечитывать её как чужую.

## Слежение

**S11. Вотч на каталог, не на файл** — закреплено (`research/settings`,
п. 6.2): редакторы заменяют файл через `rename`, и вотч на inode молчит
навсегда. `notify` + `notify-debouncer-full`, фильтр по имени файла, дебаунс
50 мс. Изменение перечитывает слой и применяет разницу на лету: шрифт, тема,
позиции доков, клавиши (K3), ручки проектов. Дедупликация по содержимому —
**допущение**: текст сравнивается с последним прочитанным, совпадение ничего
не пересчитывает.

## Кто читает

**S12. Настройки человека читает окно; демону они едут по проводу** —
закреплено с уточнением (ответ владельца 2026-09-03; A5, PR17). Настройки
демона как службы — отдельный файл на его машине (S17). Демон
`settings.json` **не читает**: после
рукопожатия и при каждом изменении файла окно шлёт `Configure { sections }`
с секциями, которые исполняет демон, — `terminal.shell`,
`terminal.scrollback`, `terminal.shell_integration`, всю секцию `projects.*`,
всю секцию `git.*` (обнаружение и темп статуса живут в демоне, G3, G11),
`plugins.<id>.enabled`, `plugins.<id>.deny` и секции плагинов `plugins.<id>.*`,
которые демон отдаёт плагинам (PL3). Демон применяет их к новым сессиям и к
карте и запоминает последнюю конфигурацию в своём состоянии (ST3), чтобы
сессия, заведённая из командной строки без окна, жила по тем же правилам.
Всё остальное — шрифт, размер, палитра, тема, доки, уведомления, язык —
свойства человека, и дальше окна не уходит. Ручки `projects.*` действуют с
момента получения, `terminal.shell` — на следующую сессию. При двух клиентах
с разными настройками побеждает последний приславший — как с размером
экрана (DM10). В удалённом сценарии это единственный способ донести настройки
человека до чужой машины.

**S17. `daemon.json` — настройки демона как службы** — закреплено (ответ
владельца 2026-09-03: демон должен быть настраиваем, в том числе из
интерфейса — удалённый доступ, токены). Это свойства **машины и службы**, а не
человека, поэтому файл лежит в каталоге настроек на машине демона, тот же
JSONC со схемой `schemas/daemon.json`, тот же загрузчик и тот же вотч; демон
читает его сам при старте и при изменении. Правится двумя путями: руками и
из окна вызовом `ConfigureDaemon { patch }` (PR11): демон правит файл через
CST у себя, так что окно на ноутбуке настроит демон на сервере, не имея
доступа к его диску. Ключи первой версии — минимум; всё про сеть появится
вместе с удалённым доступом (F2), но место у него есть с первого дня:

```jsonc
{
  "$schema": "./schemas/daemon.json",
  // "error", "warn", "info" or "debug" — the daemon's own log.  [допущение]
  "log_level": "info",
  // Seconds without sessions and clients before the daemon exits (DM4).
  "idle_exit_seconds": 1,
  // Seconds between engine snapshots of changed sessions (DM13).
  "snapshot_interval_seconds": 5,
  // Plugin host limits (PL28): properties of the daemon as a service, not of
  // the person, so they do not depend on the last client's `Configure`.  [допущение]
  "plugins": {
    "processes_per_plugin": 4, "processes_total": 16,
    "invocations_per_plugin": 64, "invocation_history": 16,
    "process_output_bytes": 1048576, "process_args_bytes": 65536,
    "process_timeout_ms": 30000, "process_timeout_max_ms": 600000,
    // Network limits (PL29) appear here once the execution model is chosen;
    // no number is fixed yet.  [открыто]
    "views_per_plugin": 64, "views_total": 256
  },
  // Phase 2: listen address, TLS, allowed identities, tokens (F2).
  "remote": {}
}
```

Граница простая: если настройка имеет смысл без единого окна (демон под
`systemd --user` на сервере), она здесь; если она про то, как человек видит и
работает, — в `settings.json`.

## Каталог ключей первой версии

**S13.** Умолчания, как они лежат в бинарнике. Пометка в комментарии:
«закреплено» — из сборки или решения; «допущение» — добавлено спекой.

```jsonc
// Defaults shipped inside the binary. Never read from disk, so never broken.
{
  "terminal": {
    // Both families travel inside the binary (D2); any other name falls back
    // to them without a check.                                    [закреплено]
    "font_family": "Lilex",
    "font_size": 13,
    // Lines of history the daemon keeps per session.              [закреплено]
    "scrollback": 10000,
    // null: the login shell from the password database, never a polluted
    // $SHELL.                                                     [закреплено]
    "shell": null,
    // Inject OSC 7 / OSC 133 integration into bash, zsh and fish through the
    // pty environment (T17). false: /proc polling only.           [допущение]
    "shell_integration": true,
    // The 16 ANSI colours come from the theme (T12); an array of 16 "#rrggbb"
    // strings replaces them for every theme.                       [закреплено]
    "palette": null,
    // Ask before pasting text that contains a newline (T6).        [допущение]
    "confirm_multiline_paste": true,
    // Linux only: selection goes to the primary selection, middle click
    // pastes it (T6).                                              [допущение]
    "primary_selection": true,
    // "visual" or "none" (T10).                                    [допущение]
    "bell": "visual",
    // "block", "bar" or "underline"; a program's DECSCUSR wins (T13).
    //                                                              [допущение]
    "cursor": "block"
  },
  "appearance": {
    // "system" follows the desktop; "light" and "dark" pin a mode. [закреплено]
    "mode": "system",
    // Theme names used in each mode, from the theme registry.     [закреплено]
    "light": "Default Light",
    "dark": "Default Dark",
    // "system" or a BCP-47 tag. Only "en" ships today (L2).        [допущение]
    "language": "system"
  },
  // Where each panel lives: "left", "right" or "bottom". Open/closed and size
  // are state, not settings. A plugin panel appears here under its panel id
  // once the plugin is installed.                                 [закреплено]
  "docks": {
    "projects": "left",
    "git": "right"
  },
  // The projects list is a map, not a live feed (D20). These are the automatic
  // moves it still makes, each with its switch.
  "projects": {
    // Starting an agent inside a registered project moves the session's home
    // there (D22).                                                 [закреплено]
    "move_on_agent_start": true,
    // The first prompt of an agent run names a session that has no name yet
    // (D21).                                                       [закреплено]
    "names_from_prompt": true,
    // Where the terminal's own title may appear: "tooltip" or "never". It is
    // never the session's name (D21).                              [закреплено]
    "live_title": "tooltip",
    // Seconds a session's folder must sit in another registered project
    // before the list marks it as elsewhere (P7).                  [закреплено]
    "elsewhere_after_seconds": 5,
    // ctrl-shift-t from a terminal: the new session inherits the active
    // session's project. false: it starts free, in the same folder.
    //                                                              [закреплено]
    "new_terminal_inherits_project": true
  },
  "agent": {
    // System notifications when no molf window is focused: "never", "waiting"
    // (the agent asks for something), "done" (waiting and turn finished).
    //                                                              [закреплено]
    "notify": "done"
  },
  // How the daemon looks for repositories inside the Source Control scope
  // (G10, G11). Numbers are starting points, not measurements.     [допущение]
  "git": {
    // Levels below the scope root to walk; the root itself is level 0.
    "discovery_depth": 3,
    // Directory names never entered. Names starting with a dot are skipped
    // as well and are not listed here.
    "discovery_excludes": ["node_modules", "target", "vendor", "dist",
                           "build", ".venv", "__pycache__"],
    // Repositories a single walk may report before it stops and marks the
    // result partial.
    "discovery_max_repos": 64,
    // Seconds between `git status` polls of a watched worktree (G3).
    "status_interval_seconds": 3
  },
  // One object per installed plugin, keyed by its id. "enabled" and "deny"
  // belong to the host; everything else is the plugin's own schema.
  //                                                                [допущение]
  "plugins": {}
}
```

Под `plugins.<id>` у каждого плагина два хостовых ключа: `enabled` (умолчание
`true`; `false` выгружает плагин и отменяет его живые операции, его панель
остаётся видимой и подписанной «Disabled») и `deny` (список возможностей из
манифеста, которые не выдаются, даже если плагин их просит: `"process"`,
`"sessions:input"`, `"dirs:sessions"` — PL15; отзыв `process` останавливает
живые операции, PL25). Остальное — по схеме манифеста.

Ключ, которого здесь нет, в первой версии не существует. Новый ключ
появляется вместе с фичей и с записью в этот файл.

## Окно настроек

**S14. Окно настроек — в v1** — закреплено (ответ владельца). Внешний вид —
по дизайну, который пришлёт владелец; здесь только поведение:

- открывается командой `settings::Open` (умолчания K8–K9), живёт как обычная
  вкладка панели или отдельное окно — решает дизайн;
- слева список секций (`terminal`, `appearance`, `docks`, `projects`,
  `agent`, по секции на установленный плагин), справа ключи секции с
  описанием из схемы;
- поиск по имени ключа и описанию;
- у каждого значения видно, откуда оно: «default» или «your settings.json»
  (S5), и кнопка «Reset», которая удаляет строку (S9);
- правка значения пишет в файл через CST сразу, без кнопки «Save»; вотч
  видит свою запись и не перечитывает её (S10);
- секции плагинов строятся из схем манифестов (PL14) — окно ничего не знает о
  плагине сверх схемы;
- ссылка «Open settings.json» (`settings::OpenFile`) открывает файл в
  `$EDITOR` в новой сессии molf в каталоге настроек; без `$EDITOR` — просьба
  системе открыть файл;
- в окне видны текущие проблемы файла (S7) с местом.

Чего в окне нет: клавиш (у них своё окно, K13), состояния, кнопок «применить».

## Настройки плагинов

**S15. Один дом `plugins.<id>`** — закреплено (`research/settings`, п. 7.2).
Столкновение имён невозможно по построению, владение видно глазами,
удалённый плагин оставляет один опознаваемый узел. Схему плагин приносит в
манифесте (PL14), и она попадает в `schemas/settings.json` (S6).

**S16. Плагин видит только свою секцию, по относительному пути** —
закреплено (`research/settings`, п. 7.3): в контракте нет способа назвать
`plugins.other.key` — путь всегда относительный. Геттеры типизированные —
`get-string`, `get-bool`, `get-number`, `get-json` — потому что секция
текстом требует парсера JSON в плагине (32 КБ артефакта); изменение секции
приходит событием `configure` с секцией целиком (push), по выбору автора.
Контракт целиком — [`plugins.md`](plugins.md), PL3.

## Что берём из research, что нет

| откуда | берём | не берём |
|---|---|---|
| `settings/spike/core/src/lib.rs` | слои, слияние, провенанс, «выбросить битый ключ и повторить», `Layer`, `Problem` | — |
| `settings/spike/core/src/edit.rs` | правка CST: set, remove | — |
| `settings/spike/core/src/watch.rs` | вотч на каталог с фильтром и дебаунсом | — |
| `settings/spike/core/src/schema.rs` | схема из секций ядра плюс манифестов | вотч плагинов на схему — заменён S6 |
| `settings/spike/wit/world.wit` | `config` с типизированными геттерами | мир-заглушка `describe` |
| `assembly/spike/crates/molf/config/default.json` | как основа S13 | — |
| `assembly/spike/crates/molf/src/config.rs` | `Paths`, чтение аргументов `--config-dir` | — |

## Приёмка

1. Пустой каталог настроек, запуск → работает на умолчаниях, `schemas/settings.json`
   появился, `settings.json` — нет.
2. `"font_size": "big"` рядом с `"scrollback": 5000` → шрифт из умолчаний,
   история 5000, одна проблема в строке состояния с путём и слоем; клик
   показывает файл и строку.
3. Синтаксическая ошибка в файле → приложение работает на умолчаниях,
   проблема со строкой и колонкой, исправление файла подхватывается без
   перезапуска.
4. Панель Source Control перетащена влево → в `settings.json` появилась
   строка `"git": "left"`, комментарии и порядок остальных ключей на месте;
   «Reset» в окне настроек удалил эту строку.
5. Файл заменён редактором через `rename` → изменение подхвачено за
   ≤ 100 мс; запись из интерфейса не перечитывается как чужая.
6. Установлен плагин со схемой → его секция появилась в окне настроек и в
   `schemas/settings.json`; редактор пользователя дополняет
   `plugins.<id>.` ключами.
7. `terminal.shell` изменён в файле → следующая сессия запускает новую
   оболочку, живые не тронуты.

## Открыто

1. **Слой проекта** — фаза 2; порядок (поверх пользователя) записан в S3.
2. **Ключи `daemon.json` для удалённого доступа** — фаза 2 (F2): адрес,
   TLS, личности, токены; форма секции `remote` не спроектирована.
3. **Уведомление плагина об изменении настроек**: `configure` целиком или
   опрос — по выбору автора в манифесте, не проверено на живом плагине.
