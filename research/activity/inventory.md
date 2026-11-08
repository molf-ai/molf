# Опись: что molf говорит человеку (2026-11-08)

Собрано агентом по коду и спеке на коммите `9b634f42`, только чтением. Основа плана D342, теперь — [spec/activity.md](../../docs/spec/activity.md). Номера W/T/D/N/R/P — по ним план сопоставляет каждое место с новым.


Что molf сообщает человеку вне содержимого терминала: где, когда, какими
словами, насколько серьёзно, сколько живёт, что можно сделать. Собрано по
коду (`crates/molf/src/gui`, `crates/molf/src/tray`, `android/.../molf/app`,
`crates/molf-mobile`), каталогам (`crates/molf/i18n/en/molf.ftl`,
`crates/molf-server/i18n/en/molf-server.ftl`, `android/.../values/strings.xml`)
и спеке/журналу (D157, D211, D236, D254, D258, D260, D300–D305, D315, D323,
D324, D330, D337, D340). Пути кода — от `crates/molf/src/` для окна и трея,
от `android/app/src/main/kotlin/molf/app/` для телефона. Где не уверен —
помечено **(?)**.

Обозначения уровня: **инфо** · **прогресс** · **внимание** · **ошибка** ·
**нужно действие**. Время жизни: **миг** (уходит сам), **до ×** (пока не
закрыли), **пока верно** (пока состояние держится).

Сразу важное для дизайна:

- В ядре уже есть **два** словаря уровней: `molf_proto::Level`
  (Error / Attention / Done / Info) — для «проблем» и для `status.level`;
  и `molf_core::status::Kind` (Connected / Not connected / Action needed) —
  для хостов. Плюс `molf_core::attention::Mark` (Waiting / Done / Failed /
  Working / Rest) — для сессий. Тосты окна знают только Error и Info.
- Тост окна — `gpui_kit` Notification: правый верхний угол (по умолчанию
  `Anchor::TopRight`, отступ 16 px под заголовком), до 10 штук, инфо
  уходит через 5 с, ошибка — до × (`vendor/crates/gpui-component/src/notification.rs:558, 872`).
- Тост телефона — системный Android `Toast.LENGTH_SHORT` (~2 с), без
  уровня и без кнопок (`App.kt:225`).

---

## 1. Окно (десктоп)

### 1.1. Места «постоянного состояния» (полосы, строки, точки, бейджи)

| # | Что | Где на экране | Повод | Что говорит (ключи / пример) | Уровень | Охват | Живёт | Действия | Код · спека |
|---|---|---|---|---|---|---|---|---|---|
| W1 | **Строка своего демона** (window status bar) | полоса во всю ширину **сразу под верхней полосой окна**, над раскладкой | связь окна со *своим* демоном не даёт ничего показать: подключение, потеря связи, демон не стартовал, место занято другим окном, не пришёл список, ждёт keyring | `daemon-connecting(-on)` «Connecting…», `daemon-reconnecting(-on)`, `daemon-failed(-on)` «molf could not start its sessions. See {log}», `daemon-seat-taken(-on)`, `daemon-no-session-list(-on)`, `daemon-keyring-wait(-on)` + `daemon-keyring-wait-detail` | ожидание — серым (инфо/прогресс); не вышло — красным с ⊗ (ошибка) по `status.level` | компьютер (этот) | пока верно | только при ожидании keyring: «Continue without history» (`daemon-keyring-wait-skip`); у ошибки кнопки нет — путь к логу текстом | `gui/window/top_bar.rs:184` · RM11b, D157/D324, D337 |
| W2 | **Бейдж «N problems»** | верхняя полоса окна, **справа**, перед шестерёнкой настроек | есть хоть одна проблема уровня ≥ Attention: ошибки `settings.json`/`keymap.json`, условия любого демона (daemon.json, net, keyring, история, сессии новее) | `config-problems` «1 problem / N problems» | цвет по худшему: красный (ошибка) / оранжевый (внимание) | приложение + все хосты | пока верно | клик — диалог Problems (W3) | `gui/window/top_bar.rs:30-40`, `gui/problems.rs` · C3, D157, D330 |
| W3 | **Диалог Problems** | модальный диалог 460 px | клик по W2 | блок на условие: значок △ цвета уровня, место моноширинно (`settings.json:3:5`, `rednite: daemon.json:4:3`, `Output history`, `Sessions`), фраза (`config-*`, `keymap-*`, `daemon-net-*`, `daemon-newer-sessions`, `condition-history-*`), «Details» с дословным текстом системы | ошибка/внимание | приложение + хосты | открыт, перерисовывается живьём | remedies: Open file, Show setting, Turn off, Unlock keyring…, Create keyring…, Dismiss (D337); Details/Hide details | `gui/problems.rs:497` · C3, D330 |
| W4 | **Status-строка под настройкой** | окно настроек, под строкой конкретной настройки | условие (W3) относится к этому ключу; уровень Info показывается **только** здесь (не в бейдже) | те же слова, что в W3 | любой из 4 (`Level`) | настройка | пока верно | те же remedies без «Show setting»; строка подсвечена, если пришли по Show setting | `gui/settings/mod.rs:585`, `gui/settings/widgets.rs:114` · D157, D330 |
| W5 | **Точка у раздела настроек** | сайдбар окна настроек, справа от пункта | худший уровень условий страницы | без слов (цветная точка 7 px) | цвет уровня | страница | пока верно | — (клик ведёт на страницу) | `gui/settings/mod.rs:363, 480, 646` · D330 |
| W6 | **Слово + точка у хоста в сайдбаре настроек** | сайдбар, строка хоста | слово — вид связи (`host-not-connected` / `host-action-needed`); точка — худший уровень *условий* демона | «Not connected» (тускло) / «Action needed» (оранжевым) + точка | внимание/инфо | хост | пока верно | клик — страница хоста | `gui/settings/mod.rs:218, 438-445` · D254, D260 |
| W7 | **Карточка состояния на странице хоста** | окно настроек → хост → верх страницы | всегда | точка (зелёная/тусклая/оранжевая по Kind), заголовок `status.head` («Connected», «Not connected since 14:02»), причина `status.title` (`host-cant-reach-title`, `host-stopped-title`, `host-sign-in-title`, `host-install-failed-title`, `host-installing-title`, `host-needs-molf-title`, `host-other-build`, `window-other-build`), пояснение `status.detail` (`link-failed-*`, `host-sessions`, `host-needs-molf-body`), дословно `status.said` (stderr ssh / путь) моноширинно | по Kind | хост | пока верно | одно действие: Try again / Start / Restart with this build / Reopen | `gui/settings/host.rs:77-160` · D219, RM11b |
| W8 | **Строка хоста внизу списка сессий** («foot line») | низ панели списка сессий, над краем | хост, который «не может быть обслужен» и у которого нет строк в списке, либо Action needed (`status.foot`) | значок диска, имя, слово вида (`host-not-connected` / `host-action-needed`) | серое ожидание / оранжевое действие | хост | пока верно | клик — поповер W9 | `gui/sessions/mod.rs:246, 272` · RM11, D211 |
| W9 | **Поповер строки хоста** | поповер над W8 (BottomLeft) | клик по W8 | `status.title` + `status.detail` + блок «said» моноширинно | как W8 | хост | до клика мимо | Settings… (на страницу хоста), Try again / Start / Restart with this build / Reopen, Copy (said) | `gui/sessions/mod.rs:435` · RM11 |
| W10 | **Полоска установки сервера** | тонкая 2 px полоса **под строкой W8** | копия `molf-server` на другой хост (`LinkState::Installing{done}`) | без текста; заголовок строки W8 при этом — «Not connected», поповер — «Installing molf on {host}» | прогресс | хост | пока ставится | — (нет отмены, кроме удаления хоста) | `gui/sessions/mod.rs:314-320`, `gui/host/status.rs:244` · D212 |
| W11 | **Строка под терминалом без связи** | полоса внизу панели терминала | сессия не на связи: свой демон («Not connected»), другой хост (его `status.title` + `detail`, если действие разрушительное), процесс не запустился | `session-not-connected`, `session-failed` «The process could not be started.», `host-cant-reach-title` и т. п. | серый текст (инфо/ошибка без различия цвета) | сессия/хост | пока верно | Try again / Start / Restart with this build / Reopen (только у другого хоста) | `gui/terminal/view/mod.rs:869, 937` · D211, D236, RM11b |
| W12 | **Панель «другая сборка» вместо терминала** | на месте области терминалов (рядом остаётся колонка списка 300 px) | свой демон другой сборки и в окне нет ни одного терминала | `window-other-build` | нужно действие | компьютер | пока верно | Reopen (`window-reopen`) | `gui/window/top_bar.rs:132` · DM13–DM20 |
| W13 | **Строка сессии «offline» и тусклость** | строка списка сессий: вторая строка вместо папки, opacity 0.45 | хост сессии не на связи | `session-offline` | инфо | сессия | пока верно | — | `gui/sessions/row.rs:96, 127, 212` · D236 |
| W14 | **Точка агента** | слот 10 px слева в строке списка; рядом с именем на вкладке | `molf_core::attention::mark`: ждёт (толстое оранжевое кольцо), закончил непросмотренным (зелёная), ошибка (красная), работает (акцент), покой (тонкое серое кольцо); уведомление программы OSC 9/777 = как «ждёт» | без слов (только tooltip строки — заголовок терминала) | внимание/готово/ошибка/инфо | сессия | пока верно (снимается взглядом/ответом) | — | `gui/sessions/mod.rs:44`, `gui/window/tab.rs:62` · S8, D299, D303, T10a |
| W15 | **Точка звонка** | на вкладке, после точки агента, 7 px, цвет `warning` | BEL в неактивной вкладке (`terminal.bell: visual`) | — | инфо(?) | сессия | до активации вкладки | — | `gui/window/tab.rs:69, 101`, `gui/table.rs:201` · T10 |
| W16 | **Вспышка рамки панели** | рамка панели терминала, 250 мс, цвет `warning` | BEL | — | инфо | сессия | миг | — | `gui/terminal/view/mod.rs:285` · T10 |
| W17 | **Пилюля диктовки** | **правый нижний угол терминала-цели** (12 px от краёв) | идёт запись / распознавание | запись: пульсирующая точка, таймер `voice-elapsed`, метр уровня; распознавание: спиннер + `voice-transcribing` | прогресс | сессия (цель) | пока идёт | клик — стоп и вставить (`voice-stop-here`), × — выбросить (`voice-discard`) | `gui/voice/mod.rs:460` · V5 |
| W18 | **Копия пилюли в верхней полосе** | верхняя полоса окна, справа, перед бейджем проблем | окно не показывает цель диктовки | точка + таймер / спиннер + «Transcribing…» | прогресс | приложение | пока идёт | клик — стоп (`voice-stop`) | `gui/voice/mod.rs:551`, `gui/window/top_bar.rs:84-90` · V5 |
| W19 | **Точка цели диктовки** | на месте точки агента: вкладка и строка списка | цель диктовки | красная пульсирующая (запись) / серая (распознавание) | прогресс | сессия | пока идёт | — | `gui/voice/mod.rs:596` · V5 |
| W20 | **Красный курсор** | курсор в терминале-цели | идёт запись | — | прогресс | сессия | пока идёт | — | `gui/voice/mod.rs:263` · V5 |
| W21 | **Полоска отправки файла** («Sending…») | строка **под терминалом**, над W11, с верхней границей | партия файлов идёт дольше 0,5 с | `file-sending` «Sending shot.png to rednite · 1.2 of 3.4 MB»; своя машина — `file-saving` | прогресс (только текст, без линейки) | сессия | пока идёт | × «Stop sending» (`file-stop`) — стоп файла и всей очереди | `gui/terminal/view/files.rs:227` · terminal.md «Полоска под терминалом», D315, D340 |
| W22 | **Рамка «Drop to send to …»** | вся панель терминала: пунктир акцента + карточка по центру | файлы держат над панелью | `file-drop-to` (только для чужого хоста; на своём — только рамка) | инфо | сессия | пока держат | — | `gui/terminal/view/files.rs:263` · D315 |
| W23 | **Метка «Restored session»** | серая подпись внутри истории, в пустой строке под вернувшимся выводом | вывод вернулся после перезагрузки/Shut down | `terminal-mark-restored` «Restored session: 30 Oct 2026, 18:42», `terminal-mark-restored-unread` | инфо | сессия | пока строка в истории | — | `gui/terminal/mark.rs` · T10b, D330 |
| W24 | **Строка поиска: «No matches»** | полоса поиска над терминалом | поиск без совпадений | `search-no-match` | инфо | сессия | пока верно | — | `gui/terminal/view/find.rs:136` |
| W25 | **Причина «недоступно» в палитре** | строка команды в палитре, серым | команда сейчас не выполнима | `palette-no-terminal`, `palette-no-tab`, `palette-disconnected(-on)`, `palette-unavailable`, `palette-no-voice(-anywhere)`, `runs-on-away/off` | инфо | команда | пока открыта | — | `gui/palette.rs:164-188` |
| W26 | **Вид хоста в «Disconnect a host…»** | деталь строки пикера | хост не на связи | `status.word` вместо «N sessions» | инфо | хост | пока открыт | — | `gui/host/mod.rs:355-370` |
| W27 | **Значок «Window N»** | верхняя полоса, слева | окон ≥ 2 | `window-badge` | инфо (идентичность) | окно | пока верно | — | `gui/window/top_bar.rs:70-82` · W8 |
| W28 | **Куда ведёт ссылка** | маленькая плашка в левом нижнем углу терминала | наведение на OSC 8-ссылку | URL | инфо | сессия | пока наведено | — | `gui/terminal/view/mod.rs:916` |

### 1.2. Тосты окна (`Shell::notice / notice_titled / fail / inform`)

Все уходят в одну очередь `Shell::notices` и показываются в окне, где фокус
(окно настроек, если оно в фокусе, иначе активное главное) — `gui/shell/notices.rs:65`.
`notice`/`notice_titled`/`fail` → **ошибка, висит до ×**; `inform` → **инфо, 5 с**.
Кнопок действий у тостов нет вовсе (только ×).

| # | Повод | Слова | Вызов | Уровень по коду |
|---|---|---|---|---|
| T1 | любой отказ демона на вызов (Spawn, Kill, Rename, MarkSeen, WindowOpened, вызовы `shell.call`, имя хоста после Add host и др.) | `errors::describe_on`: `error-failed(-on)`, `error-refused-*` (busy, observer, local-only, net-disabled, pairing-closed, no-such-device, no-address, queue-full, session-running, program-running, shutting-down(-on)), `error-no-such-session`, `error-stale(-incarnation)`, `error-too-large`, `error-unknown`, `error-unsupported(-on)`, `error-missing` | `fail()` — `gui/shell/sessions.rs:87,251,271,291`, `gui/shell/mod.rs:402,590`, `gui/host/link.rs:143,357`, `gui/shell/settings.rs:87` | ошибка (у недоступного *другого* хоста — подавлено: «скажет строка внизу») |
| T2 | ввод в завершившийся процесс | заголовок `input-ended(-on)` «“vim” has ended» + `input-ended-body` «What you typed did not reach it.»; один раз на поколение | `gui/shell/mod.rs:507` | ошибка с заголовком (единственный titled) · D217 |
| T3 | копирование выделения отказано (история сдвинулась) | `error-stale` | `gui/terminal/view/mod.rs:616` → `TerminalEvent::Problem` | ошибка |
| T4 | файлы: папка на чужой хост | `file-folders-not-sent` | `gui/terminal/view/files.rs:134` | ошибка |
| T5 | файлы: файл не прочитан / не доехал | `file-not-sent` «Couldn't send {name} to {host}.», `file-not-saved` | `files.rs:143, 380` | ошибка, **без Retry** |
| T6 | диктовка: микрофон не открылся / пропал / тишина / слишком длинно / сервис отказал / нет ключа / выключено | `voice-no-microphone`, `voice-microphone-failed/lost`, `voice-no-thread`, `voice-open-broke`, `voice-stop-broke`, `voice-silence(-macos)`, `voice-too-long`, `voice-failed`, `voice-refused`, `voice-no-api-key(-on)`, `voice-disabled(-on)` | `gui/voice/mod.rs:228, 320` | ошибка |
| T7 | диктовка: ничего не распознано | `voice-nothing-heard` | `voice/mod.rs:321` | инфо |
| T8 | диктовка: терминала-цели нет, текст в буфере | `voice-terminal-gone` | `voice/mod.rs:338` | инфо · D324 |
| T9 | `settings.json` не записан из окна настроек | `settings-not-saved-conflict/-broken/-not-an-object/-io` | `gui/shell/config.rs:237` | ошибка |
| T10 | `keymap.json` не записан | `settings-not-saved` + `settings-keymap-broken` / `settings-keymap-not-a-keymap` / io | `config.rs:292,295` | ошибка |
| T11 | `daemon.json` не записан / демона нет | `settings-not-saved` + причина; `settings-daemon-away(-on)` | `gui/shell/settings.rs:121,125` | ошибка |
| T12 | Unlock keyring не вышел | `keyring-unlock-no-keyring`, `keyring-unlock-still-locked`, `keyring-unlock-failed`, `keyring-not-unlocked`; без демона — `settings-daemon-away` | `settings.rs:134,149` | ошибка |
| T13 | Revoke устройства отказан | `errors::describe` | `gui/settings/devices/mod.rs:367` | ошибка |
| T14 | раскладка (`windows.json`) не сохранилась / не читается | `state-not-saved`, `state-unusable`, `state-untouchable` | `gui/shell/layout.rs:270,376,382` | ошибка · windowing.md (D92) |
| T15 | Reopen другой сборки не вышел | `window-reopen-missing`, `window-reopen-failed` | `gui/host/mod.rs:331,336,347` | ошибка |
| T16 | паринг: «Copy link» | `pair-link-copied` | `gui/pairing.rs:237` | инфо |
| T17 | Send test notification: нет сервера уведомлений / macOS запретил | `notify-unavailable`, `notify-denied` | `gui/shell/settings.rs:164,175` | инфо (хотя «запрещено» — по сути нужно действие) |

### 1.3. Встроенные в диалоги и страницы строки состояния

| # | Где | Повод | Слова | Уровень / вид | Действия | Код |
|---|---|---|---|---|---|---|
| D1 | диалог **Add a host** — строка шага (точка акцента + текст) | идёт попытка | `add-host-signing-in`, `add-host-installing` «Installing molf there… {percent} %» | прогресс **процентом текстом**, без полосы | Cancel | `gui/host/add.rs:217, 318` · D221 |
| D2 | диалог Add a host — исход | не дошли / уже есть | `add-host-failed` (красным) + `said` блоком или `link-failed-*` фразой + `add-host-nothing-added`; `add-host-known` | ошибка | кнопка становится Try again | `add.rs:286-317` |
| D3 | **лист вопроса ssh** под верхней полосой окна впереди | ssh спросил пароль/passphrase/новый ключ хоста/иное | `ask-passphrase`, `ask-password`, `ask-new-host` + отпечаток, `ask-other` + слова ssh, `ask-not-kept` | нужно действие | Connect / Trust, Cancel; Enter/Escape | `gui/window/ask.rs:15` · D213 |
| D4 | **диалог паринга** | открытие кода / отказ / неудачный скан / спарено | `pair-opening`; отказ `pair-net-disabled`, `pair-no-address`, `errors::describe`; красная плашка `pair-failed`; галочка + `pair-paired(-name)` + `pair-paired-about`; `pair-fresh` | прогресс / ошибка / готово | Cancel→Done, Copy link | `gui/pairing.rs:100-130, 280-345` · MB4, D324 |
| D5 | страница Microphone — проверка | тишина / сбой | `settings-only-silence` + about (внимание), причина (ошибка); «Recording», «Finishing the recording…», метр уровня | через `widgets::status_line` | Again | `gui/settings/microphone.rs:356-375` |
| D6 | Microphone — «Used for → Dictation» | диктовка недоступна | `settings-dictation-on/off`, `runs-on-away/off` | инфо (описание строки) | Set up | `microphone.rs:215-240` |
| D7 | Dictation — «Try it» | проба распознавания | `settings-try-listening`, `settings-try-waiting`, результат + `settings-try-took`; сбой через `status_line` (ошибка) | прогресс / ошибка | Start/Stop/Again | `gui/settings/dictation.rs:439-530` |
| D8 | Dictation — «Runs on» | выбранный хост недоступен/выключен | `runs-on-there/away/off`, `runs-on-choice-away` | инфо | выбор | `dictation.rs:148-192` |
| D9 | Devices — строка сети | слушается ли интерфейс | `settings-listen-bound` (зелёным) / `-not-bound` (оранжевым) / `-off` | готово / внимание | — | `gui/settings/devices/mod.rs:453-458` |
| D10 | страница демона без ответа | демон ещё не прислал настройки / недоступен | `settings-daemon-asking(-on)`, `settings-daemon-away(-on)` | инфо | — | `gui/settings/daemon.rs:110-116` |
| D11 | Notifications — «Try it» | после Send test | `settings-test-sent` вместо описания | инфо | Send test notification | `gui/settings/app.rs:466-506` |
| D12 | Keyboard — запись клавиш | недопустимая/занятая комбинация | `settings-keys-needs-modifier`, `settings-keys-not-a-key`, `settings-keys-taken` | внимание(?) | Save anyway / Cancel | `gui/settings/keyboard.rs:203-321` |
| D13 | Sessions — «Running now» | сводка | `settings-running-now` | инфо | — | `daemon.rs:262` |
| D14 | Подтверждения (диалоги-вопросы) | Stop при работающей программе; Shut down daemon; вставка нескольких строк; Remove host; Revoke | `stop-confirm-*`, `shut-down-confirm-*`, `paste-confirm-*`, `host-remove-*`, `settings-revoke-*` | нужно действие (разрушительное) | OK/Cancel | `gui/sessions/mod.rs:541-590`, `terminal/view/mod.rs:651`, `settings/host.rs:230`, `devices/mod.rs:348` |

### 1.4. Системное вне окна (от процесса окна)

| # | Что | Где | Повод | Слова | Уровень | Живёт | Действия | Код · спека |
|---|---|---|---|---|---|---|---|---|
| N1 | **Уведомление агента** | системные уведомления (Linux — свой D-Bus `org.freedesktop.Notifications`; macOS — `UNUserNotificationCenter` через GPUI; Windows — toast через GPUI) | агент ждёт / закончил ход / ошибка; OSC 9/777 программы; не про сессию на виду; только на последнем активном устройстве | заголовок — имя сессии (`notify-title-host` «{session} · {host}» для чужого хоста); текст — `notify-waiting`, `notify-done`, `notify-failed` или слова программы (≤200 симв.) | внимание (ждёт) / готово / ошибка; звук по `agent.sound` | одно на сессию, новое заменяет, снимается когда увидели/кончилась | клик / кнопка «Show» (`notify-show`, Linux) — показать сессию | `gui/notify.rs`, `gui/shell/sessions.rs:335` · S11, D300, D301, D305 |
| N2 | **Просьба внимания** (прыжок Dock / мигание кнопки панели задач) | Dock / taskbar | агент ждёт, `agent.attention`, ни одно окно molf не в фокусе | — | внимание | один раз на просьбу | — | `gui/shell/sessions.rs:381` · D301 |
| N3 | Тестовое уведомление | системные | Send test | `notify-test-title`, `notify-test-body` | инфо | — | — | `gui/shell/settings.rs:157` |
| N4 | Окно пароля keyring | системный диалог keyring (рисует ОС) | демон при старте/по Unlock просит открыть хранилище | системные слова; имя записи — `restore-keyring-item`, `restore-keyring-name` | нужно действие | до ответа | системные | daemon · DM12b, D337 |
| N5 | Запрос брандмауэра Windows | системный | первое прослушивание сети | системные (подсказка в паринге — `pair-reach-firewall`) | нужно действие | — | — | `gui/pairing.rs:226` |

---

## 2. Трей (`molf --tray`, отдельный процесс)

| # | Что | Где | Повод | Слова | Уровень | Живёт | Действия | Код · спека |
|---|---|---|---|---|---|---|---|---|
| R1 | Иконка есть / нет | область уведомлений / строка меню | есть демон — есть иконка; нет демона — нет иконки | — | инфо | пока демон | клик (Linux) — окно | `tray/mod.rs` · TR1–TR3 |
| R2 | **Точка внимания на иконке** | правый нижний угол иконки, **оранжевая в белом кольце** (Linux: `NeedsAttention` + pixmap; macOS: `CALayer`; Windows: второй HICON) | хоть одна сессия «хочет взгляда»: ждёт, программа просит, ход закончен и не увиден | — | внимание (даже для «закончил» — тоже оранжевая) | пока верно | — | `tray/mod.rs:331`, `tray/linux.rs:37`, `tray/macos.rs:81-164`, `tray/windows.rs:146` · TR5 |
| R3 | Меню и подсказка | меню иконки, tooltip | всегда | `tray-sessions` «N sessions running», `tray-agents-waiting` (если >0), `tray-open-window`, `tray-shut-down-daemon`; tooltip `tray-title` + число сессий | инфо | пока верно | Open window, Shut down daemon | `tray/linux.rs:52-67`, `tray/macos.rs:133-158` · TR4 |
| R4 | **Уведомление трея** | системное уведомление (**только Linux**; на macOS/Windows — только в лог) | окно некуда открыть (нет дисплея); окно упало при старте | `tray-no-window` + `tray-no-display` / `tray-no-display-to-ask-on`; `tray-window-failed` + `tray-window-failed-see-log` | ошибка | не снимается, не заменяется | — | `tray/mod.rs:116, 146, 191`, `tray/linux.rs:149` · D323 |

---

## 3. Телефон (Android)

| # | Что | Где на экране | Повод | Слова (`strings.xml`) | Уровень | Охват | Живёт | Действия | Код · спека |
|---|---|---|---|---|---|---|---|---|---|
| P1 | **Строка под шапкой хоста** (вид) | главная, шапка: имя хоста ▾ и строка под ним | вид хоста не Connected; иначе — «ждут на другом хосте» или адрес | `host_not_connected` (тускло), `host_action_needed` (оранжевым); `waiting_elsewhere`, `waiting_elsewhere_count` (оранжевым); адрес | внимание / инфо | хост | пока верно | тап — лист хостов | `ui/HomeScreen.kt:176` · MB (шапка), D254, D260 |
| P2 | **LineBanner** — причина и действие | главная, **строка под шапкой**, над списком | хост подключается / недоступен / отозвал телефон | `host_connecting_to`, `host_cant_reach_title`, `host_not_paired_body` | прогресс / внимание / нужно действие (все одним серым текстом) | хост | пока верно | Try again / Pair again | `ui/HomeScreen.kt:148` · D250 |
| P3 | Список тускнеет | главная, список сессий alpha 0.45 | хост не на связи | — | инфо | хост | пока верно | — | `HomeScreen.kt:99` |
| P4 | Пустые состояния списка | вместо списка | нет сессий / ещё не пришли | `no_sessions`, `no_sessions_yet` | инфо | хост | пока верно | — | `HomeScreen.kt:102` |
| P5 | **Лист хостов** — строки состояния | нижний лист (ModalBottomSheet) | каждый хост | `host_not_connected`/`host_action_needed`, `waiting_sessions_count` (оранжевым), `address_sessions_count` | как P1 | хост | пока открыт | выбрать, Forget | `ui/Hosts.kt:60-70, 234` |
| P6 | **Точка агента** | слот слева в строке сессии | та же `attention::mark`: ждёт — оранжевое кольцо, закончил — зелёная, ошибка — красная, работает — акцент, покой — серое кольцо | — | как W14 | сессия | пока верно | — | `ui/Rows.kt:56` · S8 |
| P7 | **Тост-«notice»** | системный Android Toast (низ экрана, ~2 с) | отказ ядра/демона: ввод, сессии нет, копирование, переименование, остановка, новая сессия; голос | `notice_input_rejected`, `notice_no_such_session`, `notice_stale`, `notice_copy_failed`, `notice_rename_refused`, `notice_stop_refused`, `notice_spawn_failed`, `voice_nothing_heard`, `voice_terminal_gone`, `voice_no_api_key(_on)`, `voice_disabled(_on)`, `voice_too_long`, `voice_refused`, `voice_failed` | без уровня (ошибки и новости выглядят одинаково) | сессия / хост (`_on`) | миг | — | `App.kt:61, 225-262`, `crates/molf-mobile/src/types.rs:388` · MB (D91) |
| P8 | **Полоса записи** | **над клавишами**, 48 dp | диктовка: запись / распознавание | красная точка, таймер `voice_elapsed`, уровень 18 полосок; спиннер + `voice_transcribing` | прогресс | сессия | пока идёт | × `dictate_discard`; стоп — кнопкой микрофона в рядах клавиш | `ui/TerminalScreen.kt:246` · V5 |
| P9 | Красный курсор | терминал | запись | — | прогресс | сессия | пока идёт | — | `TerminalScreen.kt:161` |
| P10 | **Полоска отправки** | над клавишами, 56 dp, после 0,5 с | файлы едут | значок картинки, имя файла, **LinearProgressIndicator**, `sending` «Sending… 1.2 of 3.4 MB» (без имени хоста) | прогресс | сессия | пока идёт | × `sending_stop` | `ui/Files.kt:145` · MB (файлы), D340 |
| P11 | **Snackbar «не доехало»** | над клавишами (собственная разметка «под Snackbar», светлый фон) | файл партии не дошёл | `send_failed` «Couldn't send {name} to {host}.», `send_failed_here` | ошибка | сессия | **до Retry или ухода из терминала** | **Retry** (партия заново целиком) | `ui/Files.kt:200`, `CoreBridge.kt:457, 516, 620` · MB, plan/files.md п.11 |
| P12 | Лист «Send to» | нижний лист | Поделиться → molf | `send_to`, `send_one_sized`, `send_files`, пусто — `no_sessions` | инфо | хост | пока открыт | выбор сессии | `ui/Files.kt:84-117` |
| P13 | **Экран паринга** | поверх камеры, карточка по центру | идёт паринг / ошибка / камера выключена | `pairing` «Pairing…» (акцентом); ошибка красным: `pair_not_a_link`, `pair_unreachable`, `pair_refused`, `pair_failed`; `camera_off` | прогресс / ошибка / нужно действие | телефон | пока верно | Paste a pairing link; Allow the camera | `ui/PairScreen.kt:97-170` · MB4 |
| P14 | Настройки телефона — Runs on | экран Settings | хост диктовки недоступен/выключен | `runs_on_away`, `runs_on_off`, `runs_on_none`, `runs_on_choice_away` | инфо | телефон | пока верно | выбор | `ui/SettingsScreen.kt:57-120` · RM15, D214 |
| P15 | **Уведомление Android** | шторка; канал «Agents waiting for you» (HIGH, всплывает со звуком) или «Finished turns» (LOW) | агент ждёт / ошибка / программа просит (OSC 9/777) / закончил; **только пока приложение открыто** | заголовок — имя сессии; текст — `notify_waiting/done/failed` или слова программы; подстрока — имя компьютера (если их >1) или заголовок программы; на экране блокировки — только «molf» + событие | внимание / готово / ошибка | сессия | одно на сессию, снимается `attention_gone` | тап — открыть сессию | `Notifier.kt:44` · MB9, D157, D301, D305 |
| P16 | Запросы разрешений | системные диалоги | уведомления (Android 13+, когда есть хост), микрофон, камера | системные | нужно действие | — | — | `App.kt:43-56, 119-140`, `PairScreen.kt` |
| P17 | Подтверждения | диалоги | Stop с программой; Forget host | `stop_confirm_*`, `forget_confirm_*` | нужно действие | — | — | `ui/SessionActions.kt:142`, `ui/HomeScreen.kt:216` |
| P18 | Нет микрофона в рядах клавиш | ряды клавиш | ни один хост не слышит (V8) | — (клавиши просто нет) | — | — | — | — | `TerminalScreen.kt:94-98` |

Чего у телефона **нет** (по коду): «проблем» демонов (`conditions` ядро
телефона не берёт — `crates/molf-mobile/src/host.rs:637`); строки состояния
в экране терминала (обрыв связи там не виден, только тусклость/строка на
главной); меток «Restored session» (телефон видит пустую строку, T10b);
звонка (BEL) в любом виде; хода установки сервера, «другой сборки»,
остановленного хоста (у телефона лишь Connecting / Away / NotPaired —
`types.rs:139`).

---

## 4. CLI (для полноты)

Терминал, stderr/stdout, без уровней: `cli-*` в `molf.ftl` (опции, нет
дисплея, рука окну на другом столе — `cli-window-opened-there` и т. п.) и в
`molf-server.ftl` (`cli-daemon-*`, `cli-restart-*`, `cli-pair-*`,
`cli-device-*`). `molf-server pair` печатает QR и ждёт. Здесь не разбираю.

---

## 5. Несостыковки

### 5.1. Одно и то же — в разных местах и по-разному

1. **Состояние связи с демоном живёт в трёх местах в зависимости от того,
   чей это демон.** Свой — полоса под верхней полосой окна (W1), чужой —
   строка внизу списка сессий + поповер (W8/W9), плюс строка под терминалом
   (W11), плюс карточка на странице хоста (W7), плюс слово в сайдбаре
   настроек (W6), плюс слово в пикере (W26), плюс «offline» в строке (W13).
   Свой демон другой сборки — вообще в W8 (`status.foot`), а не в W1, и ещё
   панелью вместо терминала (W12). Правило «где» — в
   `molf_core::status::Standing { bar, foot }`, но визуально это семь
   разных компонентов.
2. **Прогресс установки сервера** показан тремя способами: тонкая полоса
   без текста под строкой хоста (W10), «Installing molf there… 42 %»
   текстом без полосы в диалоге Add host (D1), заголовок «Installing molf
   on X» без процентов в поповере/на странице хоста/под терминалом (W7, W9,
   W11; `status.progress` они не рисуют).
3. **Прогресс отправки файла**: в окне — строка текста без линейки, с
   именем хоста (W21); на телефоне — линейка + текст без имени хоста (P10).
4. **Сбой отправки файла**: в окне — красный тост ошибки без Retry,
   висит до × где-то в правом верхнем углу (T5); на телефоне — плашка над
   клавишами с Retry, привязанная к терминалу (P11). Папка на чужой хост —
   тоже тост-«ошибка», хотя это скорее отказ по правилу.
5. **Диктовка**: в окне — пилюля в углу терминала (W17) + копия в верхней
   полосе (W18) + точка цели (W19) + курсор (W20); на телефоне — полоса
   над клавишами (P8). Ошибки диктовки: окно — тост-ошибка до × с деталью
   (T6); телефон — 2-секундный Toast без детали (`voice_refused`
   без статуса).
6. **Отказ демона**: окно — тост-ошибка (T1, слова `errors::describe_on`);
   телефон — Toast с отдельным, более общим набором фраз (P7), набор
   причин у них разный (у телефона «The session could not be renamed.», у
   окна — точная причина `error-refused-*`).
7. **Проблемы конфигурации** в окне имеют четыре выхода (бейдж, диалог,
   точка в сайдбаре, Status под настройкой) — а «не сохранилось» про те же
   файлы идёт тостом (T9–T11), а «раскладка не сохранилась/не читается»
   (T14) — тоже тостом, хотя по сути это долгое условие файла
   (`windows.json`), которое просится в Problems.
8. **«Демона нет» в настройках** — одновременно текстом вместо страницы
   (D10) и тостом-ошибкой при попытке правки/Unlock (T11/T12). D157
   предписывал «поля выключены, Status инфо, тоста нет» — D324 это
   отложил, расхождение осталось.
9. **Хост с другой сборкой**: в спеке `remote.md` RM11 (строки ~210-218)
   ещё описан вопрос «Restart molf on …? N sessions will close» с Not now
   / Restart, а RM11a и код (`host-other-build-restart`, один клик, без
   вопроса) — уже нет. Спека сама себе противоречит.

### 5.2. Одно место — для разных по смыслу вещей

1. **Тост ошибки** (до ×) несёт и отказ демона, и сбой микрофона, и
   «settings.json не записан», и «раскладка не читается», и «ввод не
   дошёл», и «файл не доехал» — всё одним красным видом, без действия.
2. **Тост инфо** несёт и «Link copied» (подтверждение действия), и «Nothing
   was recognised» (результат), и «macOS keeps molf from notifying» (по
   сути нужно действие, но уходит через 5 с без кнопки «Open System
   Settings», которую D157 обещал).
3. **Оранжевый `warning`** означает: агент ждёт (кольцо), звонок (точка на
   вкладке и вспышка рамки), «Action needed» хоста, проблема уровня
   Attention, «Not listening» в Devices, точку трея (в т. ч. для «закончил
   и не увидели», которое в списке зелёное).
4. **Сайдбар настроек у хоста**: слово (вид связи, `Kind`) и точка
   (уровень условий демона, `Level`) стоят рядом и значат разное.
5. **Строка под терминалом (W11)** — и «процесс не запустился» (ошибка),
   и «нет связи» (ожидание) — одним серым цветом; рядом с ней сверху
   полоска файлов (W21) того же вида.
6. **Верхняя полоса окна** держит и бейдж проблем, и копию диктовки, и
   «Window N», и кнопку возврата вкладки — плюс над ней/под ней ещё
   полоса своего демона.

### 5.3. Без закрытия, повтора или с не тем временем жизни

- Тосты окна: **ни у одного нет действия** (Retry, Open settings, Show) —
  только ×. Ошибочные висят до ×, и их может набраться до 10.
- T5 (файл не доехал) — без Retry (у телефона есть).
- T14 (раскладка) — тост, хотя состояние длится до перезапуска.
- W1: «daemon-failed» — путь к логу текстом, кнопки «Open log» / «Try
  again» нет (у W9/W7 для других хостов кнопка есть).
- W10: установку сервера нельзя отменить (только удалить хост).
- R4: уведомления трея не снимаются и не заменяются (в отличие от N1), и на
  macOS/Windows их нет совсем — клик по «Open window» без дисплея там
  молчит.
- P7: Android Toast нельзя прочитать дольше 2 с, нельзя повторить, нет
  уровня.
- P2: «Connecting…», «can't reach», «no longer lets this phone in» — один
  серый текст, хотя последнее — «нужно действие».
- Метка «Restored» (W23) — только в окне; на телефоне пустая строка.
- Звонок — только вкладка окна; не в списке сессий, не в трее (решено), не
  на телефоне.

### 5.4. Расхождения с решениями

- D157 «системное уведомление — только агенты»: трей шлёт свои системные
  уведомления (R4, разрешено позже D323), уведомления программ OSC 9/777
  тоже идут (D300).
- D157 «тост — только инфо и ошибка; у внимания своё место» — соблюдено
  формально, но «внимания» как вида тоста нет вовсе, и что-то вроде
  `notify-denied` ушло в инфо.
- D157 уровни «у каждого свой значок»: в коде значок △ (`Glyph::Alert`)
  одинаковый для всех уровней в Problems и Status-строке
  (`problems.rs:524`, `widgets.rs:130`), разница только цветом; ⊗ есть
  лишь в W1.
- D324 сознательно оставил: Toast вместо Snackbar на телефоне, «Copied» на
  кнопке, две точки трея, общий Status-компонент для страниц — это и есть
  «долг» единообразия.

### 5.5. Дублирование механизмов в коде

- Окно: **одна** очередь тостов (`Shell::notices`) — хорошо; но рядом
  `TerminalEvent::Problem(String)` (терминал → shell → тот же тост),
  отдельные локальные состояния в диалогах (Add host `Phase`, Pairing
  `State`, Microphone `Check`, Dictation `Trial`, Keyboard `refused`),
  `widgets::status_line` (используется в 3 местах), ручные строки
  `status_line` терминала, `sending_strip`, `search_bar`, `top_bar::status`,
  `other_build` — каждая со своей разметкой (`h_flex` + `border_t_1` +
  `text_sm` + `muted_foreground` повторены).
- Три функции точек: `sessions::agent_dot` (S8), `settings::dot` (уровни),
  `voice::target_dot`/`beacon`; плюс встроенный кружок звонка в `tab.rs`,
  плюс кружок вида на странице хоста (`settings/host.rs:53`), плюс
  точка шага в Add host. Цвет уровня считается в двух местах:
  `problems::level_color` (theme) и `widgets::status_line` (Colors).
- Тексты состояния хоста — централизованы (`host::status::of`), но каждое
  из 7 мест рисует свою вёрстку.
- Телефон: `Notice` из ядра → `CoreBridge.state.notice` → `NoticeToast`;
  файлы — своё состояние `sending/sendFailed` в мосте; диктовка —
  `state.dictation`; вид хоста — `HostStatus` из ядра. Единого слоя нет.
- Системные уведомления: окно — `gui/notify.rs` (3 бэкенда), трей —
  `tray/linux.rs::tell` (отдельный D-Bus-вызов), телефон — `Notifier.kt`.

---

## 6. Механизмы в коде (как проведено)

**Окно.**

1. `Shell::notice(text)` / `notice_titled(title, text)` / `fail(host,
   &CallError)` / `inform(text)` (`gui/shell/notices.rs`): кладут
   `Notice::{Problem, Titled, Info}` в `shell.notices`, `cx.defer(show_notices)`
   выбирает окно (настроек, если в фокусе, иначе активное главное) и
   пушит `gpui_kit` `Notification` (Error — без автоскрытия, Info — 5 с).
   `fail` переводит `CallError` словами `errors::describe_on`, называя хост
   при нескольких (D258), и молчит про отключённый чужой хост. Окно
   закрылось — уведомления ждут следующего. В тестах — `shell.said`.
2. `TerminalEvent::Problem(String)` — терминал (копирование, файлы) шлёт
   событие, `gui/shell/sessions.rs:134` превращает его в `notice`.
3. **Состояние хоста**: `molf_core::status::of(link)` → `Standing { kind,
   level, action, bar, foot }`; окно оборачивает в `host::status::Status`
   (`gui/host/status.rs`) со словами: `word`, `head`, `title`, `detail`,
   `said`, `action`, `progress`. Читают: `top_bar::status` (если `bar`),
   `sessions::foot` (если `foot`), `terminal::status_line`, страница
   хоста, сайдбар настроек, пикер, `top_bar::other_build`. Действие —
   `Shell::act_on(host, Action)`.
4. **Проблемы**: `problems::shown(shell)` собирает `Shown { host, level,
   place, message, detail, about, remedies: Vec<Fix> }` из
   `config_problems()` окна и `daemon_conditions_of(host)` каждого демона
   (`molf_proto::Condition { kind, level, about, remedies }`); читают бейдж
   (`top_bar`), диалог (`problems::open_dialog`), `SettingsView::keyed`
   (Status под настройкой) и точки сайдбара. Действия — данные (`Fix`),
   исполняет `problems::carry_out`. Это самый «системный» механизм из всех.
5. **Внимание сессий**: `molf_core::attention` (через `table.lists`) даёт
   `Effect::{Note, Retract, MarkSeen, Wait}`; `Shell::note` строит
   `notify::Note` → `Desktop::show/retract`; `attention::mark(info)` рисуют
   `agent_dot` (список, вкладка) и трей (`Summary`). Звонок —
   `table.bells` + `TerminalView::flash`.
6. **Диктовка**: `Shell.voice.active: Option<Dictation{phase,...}>`;
   рисуют `voice::pill` (терминал), `voice::badge` (верхняя полоса),
   `voice::target_dot`, `voice::cursor_color`. Ошибки → `notice/inform`.
7. **Файлы**: `TerminalView.sending: Option<Sending>` →
   `sending_strip` под терминалом; ошибки → `TerminalEvent::Problem`.
8. **Диалоги и страницы** держат своё состояние и рисуют его сами;
   общий кирпич — `settings::widgets::status_line(level, text, detail,
   buttons)`.
9. Системное: `gui/notify.rs` (`Desktop` — D-Bus на Linux, GPUI
   `show_system_notification` на macOS/Windows), `window.request_attention()`.

**Трей.** `tray::Summary { sessions, waiting, attention }` из
`attention::mark` → платформа рисует меню, tooltip и точку; `tell()` —
разовое уведомление на Linux.

**Телефон.** Ядро (`crates/molf-mobile`) вызывает `Listener`: `notice(host,
Notice)` → `CoreBridge` кладёт `notice/noticeOn` в `UiState` → `NoticeToast`
(Android Toast) → `noticeShown()`; `attention/attention_gone` →
`Notifier.show/retract`; `hosts_changed` → `HostInfo.status: HostStatus {
kind, reason, action }` → шапка, `LineBanner`, лист хостов;
`dictation*` → `UiState.dictation` → `RecordingBar`; файлы — в самом
мосте Kotlin (`sendFiles` → `UiState.sending/sendFailed` →
`SendingStrip`/`SendFailedBar`). Ошибки паринга — `PairError` → текст на
экране паринга.

**Что уже общее у окна и телефона**: `molf_core::status` (вид, причина,
действие, уровень, место), `molf_core::attention` (точки, уведомления,
«ждут»), тексты событий уведомлений. Не общее: тосты/notice (у окна
`String` из `errors.rs`, у телефона enum `Notice` и свои фразы), прогресс,
проблемы (только окно).
