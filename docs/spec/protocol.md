# Протокол

Провод между демоном и любым клиентом: окном, командной строкой, тестом,
позже — телефоном. Один протокол на все сценарии (у orca их три, и это урок,
а не образец).

Источники: [`research/remote`](../../research/remote/) (`spike/crates/proto`,
`log.md` пп. 3–5, `measurements.md`); ответы владельца 2026-09-02 (ввод
событиями, размер экрана); D24 (снимки плагинов по тому же проводу).

## Транспорт и рукопожатие

**PR1. WebSocket поверх unix-сокета** — закреплено. Кадрирование —
WebSocket, не своё: телефону оно нужно в любом случае, а второе кадрирование
для местного случая было бы вторым местом для ошибок. Реализация —
`tungstenite` без умолчальных фич, с `handshake`.

**PR2. Версия и кодировка — в подпротоколе** — закреплено:
`Sec-WebSocket-Protocol: molf.<версия>.<кодировка>`, например `molf.1.msgpack`.
Чужой или будущий подпротокол получает отказ на рукопожатии, до первого
сообщения. Кодировок две на один набор типов: `json` (читается в захвате,
разбирается браузером без библиотеки) и `msgpack` (то же, меньше байт; окно
просит его). Кодировка фиксирована на всю жизнь соединения.

**PR3. Первые сообщения** — `ClientHello { protocol, client, capabilities }`
и `ServerHello { protocol, daemon, capabilities, uptime_secs }`. `daemon` —
строка версии сборки; `uptime_secs` отличает тот же демон от нового на том же
сокете.

## Версионирование

**PR4. Номер протокола растёт, только когда старый собеседник перестаёт
понимать поток вообще** — закреплено. Сейчас `PROTOCOL = 1`.

**PR5. Всё меньшее — возможность с именем** — закреплено. Обе стороны
объявляют список строк; сторона пользуется вызовом или полем, только если
собеседник его назвал. Демон отдаёт `SERVED` (что реально реализовано в этой
сборке), не `CAPABILITIES` (словарь крейта): разница между «протокол знает» и
«эта сборка умеет» — обязательная. Имена в первой версии:

```
session.spawn  session.attach  session.input  session.resize  session.kill
session.scroll  session.search  session.colors  session.rename
screen.delta  screen.scroll  screen.links
map.projects  map.sessions           # карта: проекты, дома, имена (DM17)
agent.events                          # хуки агента (DM15)
git.watch  git.status  git.stage  git.commit     # сервис git (DM19)
plugin.manifests  plugin.panels  plugin.events   # хост плагинов (PL5)
daemon.configure                      # настройки человека от смотрящего (PR17)
daemon.settings                       # настройки демона как службы (S17)
window.open                           # A4: просьба открыть окно
daemon.shutdown
```

**PR6. Незнакомое игнорируется, а не рвёт соединение** — закреплено. Каждое
перечисление внутренне тегировано (`t`, `call`, `result`, `update`) и несёт
ветку `Unknown` с `#[serde(other)]`; каждое поле, добавленное после первой
версии, — `#[serde(default)]`. Тест
`a_message_from_a_newer_peer_is_ignored_rather_than_fatal` обязателен: если он
падает, живой демон перестаёт годиться новому окну, и человека просят убить
агента ради обновления.

**PR7. Имена полей на проводе — в обеих кодировках** для управляющих
сообщений (`with_struct_map` у MessagePack). Горячий путь — строки экрана и
ввод — позиционные кортежи; изменение их формы — смена номера протокола.

## Форма сообщений

**PR8. Три вида от клиента, три от демона** — закреплено:

| от клиента | зачем |
|---|---|
| `Hello` | рукопожатие |
| `Request { id, call }` | вызов с ответом; `id` возвращается в `Reply` |
| `Input` | ввод в сессию — вне конверта запросов: самое частое сообщение, не может провалиться так, чтобы клиент мог что-то сделать, и не должно класть запись в таблицу ожидающих на каждый символ |

| от демона | зачем |
|---|---|
| `Hello` | рукопожатие |
| `Reply { id, result }` | ответ; `result` — `Ok`, данные или `Error { code, message }` с кодами `no_such_session`, `unsupported`, `refused`, `failed`; `message` — диагностика для журнала, текст человеку подбирает окно по коду (L5) |
| `Update` | непрошеное: экран, список сессий, карта, метаданные, агент, git, плагины |

**PR9. Дельта экрана** — закреплено (`screen.rs`):

- `ScreenDelta { session, generation, cols?, rows_total?, full, scroll, rows, cursor?, fg?, bg?, scrollback? }`;
- строка — `Row(index, Vec<Span>)`, пробег — `Span(text, fg?, bg?, link?)` c
  `0xRRGGBB`, `None` значит «цвет экрана по умолчанию»; `link` — адрес OSC 8,
  уходит только клиенту, назвавшему `screen.links` (T9);
- **чего не менялось, того нет на проводе**: отсутствующее поле значит
  «оставь как было», не «ноль»;
- `scroll` — «видимая часть уехала вверх на n, потом применяй строки»;
  уходит только клиенту, назвавшему `screen.scroll`; иначе — целые строки,
  дорого, но никогда неверно;
- `full` — путь восстановления, не оптимизация: подключение, ресайз, отставший
  клиент (`generation` не `+1` к его копии) — всё сюда, и клиент выбрасывает
  свою копию;
- `generation` растёт на единицу на каждый экран сессии; клиент, у которого
  оно не сошлось, просит `Attach` заново.

**PR10. Темп просит клиент** — закреплено: `Attach { interval_ms }`. Окно
просит кадр (16 мс), телефон — 250 мс и платит в 6–11 раз меньше. Потолок
трафика при темпе телефона — около 4 КБ на полную перерисовку 120×40, что бы
ни происходило на той стороне; это число из `measurements.md` — порог
регрессии (TS7).

## Каталог вызовов

**PR11.** Первая версия. Столбец «возможность» — имя из PR5.

| вызов | возможность | ответ |
|---|---|---|
| `ListSessions` | — | `Sessions { sessions }`; `SessionInfo` несёт id, имя, каталог, заголовок, размер, `alive`, foreground и его каталог, `Scrollbar`, дом, состояние агента |
| `Spawn { cwd, program?, args?, cols, rows, name?, scrollback?, colors?, home? }` | `session.spawn` | `Spawned { session }` |
| `Attach { session, cols, rows, interval_ms? }` | `session.attach` | `Screen { screen }` — полный экран; дальше дельты |
| `Detach { session }` | `session.attach` | `Ok` |
| `Resize { session, cols, rows }` | `session.resize` | `Ok`; DM10 |
| `Input` — см. PR12 | `session.input` | без ответа |
| `Kill { session }` | `session.kill` | `Ok`; P27 |
| `Rename { session, name? }` | `session.rename` | `Ok`; пустое имя возвращает лестницу (P12) |
| `SetColors { session, fg, bg, palette? }` | `session.colors` | `Ok`; `palette` — 16 ANSI-цветов; тема принадлежит смотрящему (D25) |
| `Scroll { session, to: Top \| Bottom \| By{rows} \| Row{row} }` | `session.scroll` | `Ok`; экран приходит дельтой |
| `Search { session, query, direction, from? }` | `session.search` | `Match { row, col, len }` или `NotFound`; T8 |
| `CreateProject { root }`, `RemoveProject { root }`, `RenameProject { root, name? }` | `map.projects` | `Ok` или `Error`; P1–P3 |
| `MoveSession { session, home? }` | `map.sessions` | `Ok`; P6 |
| `CheckProjectPath { path }` | `map.projects` | `PathCheck { kind: Git{root, branch} \| Folder \| Already{name} \| Inside{name} \| Missing }`; P1 |
| `GitWatch { root }`, `GitUnwatch { root }` | `git.watch` | `Ok`; включает опрос, пока есть смотрящие (G3) |
| `GitStatus { root }`, `GitStage`, `GitUnstage`, `GitCommit { root, message, paths? }` | `git.*` | [`git.md`](git.md) |
| `Configure { sections }` | `daemon.configure` | `Ok`; PR17 |
| `DaemonSettings` | `daemon.settings` | `DaemonSettings { values, problems }` — содержимое `daemon.json` с провенансом (S17) |
| `ConfigureDaemon { patch }` | `daemon.settings` | `Ok`; демон правит `daemon.json` через CST у себя, применяет и рассылает `Update::DaemonSettings` |
| `PluginEvent { plugin, event }` | `plugin.events` | `Ok`; PL7 |
| `PluginManifests` | `plugin.manifests` | список манифестов и состояний плагинов |
| `OpenWindow { cwd }` | `window.open` | `Ok`; демон пересылает окну (A4) |
| `Shutdown` | `daemon.shutdown` | `Ok`, затем закрытие |

**PR12. Ввод — события клавиш, кодирует движок** — закреплено ответом
владельца:

```
Input::Key   { session, key, mods, text? }     # физическая клавиша по словарю GPUI, модификаторы, введённый текст
Input::Paste { session, bytes }                # буфер обмена: bracketed paste ставит движок
Input::Mouse { session, kind, button, col, row, mods }   # только когда программа включила мышь
Input::Focus { session, focused }              # для focus-reporting
```

Демон кодирует нажатие `ghostty_key_encoder` с режимами своего терминала
(kitty keyboard, application cursor, `modifyOtherKeys`) — одна инстанция
правды о режимах, окно о них не знает. Ввод — позиционный кортеж (PR7).

**PR13. Обновления** — `Update::{Screen, SessionAdded, SessionChanged,
SessionExited, Meta, Agent, Map, Git, PluginPanel, PluginNotify,
PluginManifests, DaemonSettings, OpenWindow}`. `PluginPanel { plugin, view, set_inputs }` —
панель и элемент полосы состояния из `view` плюс накопленные за вызов
`set-input`; `PluginNotify { plugin, text, level }` — из импорта `notify`
(PL6). `Meta` — заголовок, каталог, звонок и
`modes` (мышь включена программой, alt-screen, bracketed paste — то, что окну
нужно знать, чтобы решать, кому отдать колесо и клик, T5); `Map` — проекты и
дома целиком (карта маленькая, дельта не нужна); `Git { root, branch,
staged, unstaged, untracked }` — только при отличии от прошлого (G8);
`SessionInfo` несёт `home` и `agent` (P29); остальные — см. свои файлы.

## Поведение соединения

**PR14. Исходящее — первым**: в потоке соединения окна нажатие уходит раньше
любой очереди входящих экранов (`research/remote/spike/crates/client`).

**PR15. `Client::call` блокирующий** — допущение для локального сокета (доли
миллисекунды). По сети (фаза 2) — переделать на ожидание с таймаутом; окно
не должно звать `call` из обработчика отрисовки уже сейчас.

**PR16. Разрыв соединения**: окно помечает все сессии «не подключено»,
пытается переподключиться раз в секунду, при успехе усыновляет по
идентификаторам (W28). Демон при уходе клиента отсоединяет его от сессий и
пересчитывает DM4.

**PR17. Настройки едут от смотрящего** — допущение по A5: демон **не читает**
`settings.json`. Окно после рукопожатия и при каждом изменении файла шлёт
`Configure { sections }` с секциями, которые исполняет демон (`terminal.*`,
`projects.*`, `plugins.*`, S12); демон применяет их к новым сессиям и к карте
и запоминает последнюю конфигурацию в своём состоянии (ST), чтобы сессия,
заведённая из командной строки без окна, жила по тем же правилам. При двух
клиентах с разными настройками побеждает последний — как с размером (DM10).
В удалённом сценарии это единственный способ донести настройки человека до
чужой машины.

## Что берём из research, что нет

| откуда | берём | не берём |
|---|---|---|
| `remote/spike/crates/proto` | всё: `messages.rs`, `screen.rs`, `wire.rs`, тесты совместимости, `molf schema` | `Input { data: bytes }` заменяется PR12 |
| `remote/log.md` п. 3 | отказ от protobuf, postcard, CBOR — и его доводы | — |

## Приёмка

1. `molf schema` печатает схему; сообщение из схемы с лишним полем и
   незнакомым вызовом разбирается без ошибки в обеих кодировках.
2. `./scripts/traffic.sh` (переносится из `remote`): `seq 1 200000` — ≤ 50 КБ
   по проводу; перерисовка экрана ×300 при темпе 250 мс — ≤ 25 КБ.
3. Два клиента на одной сессии: ресайз в одном → у другого `full` с новой
   геометрией; ввод из обоих доходит по порядку.
4. Клиент на `molf.2.json` → отказ на рукопожатии с внятной строкой.

## Открыто

1. **Сеть, TLS, тайлнет, спаривание** — фаза 2.
2. **Сжатие** (`permessage-deflate`) не включалось и не мерялось.
3. **Задержка нажатия** по проводу не мерялась; порог для TS7 — «≤ 1 кадр по
   локальному сокету», взять числом при первом замере.
