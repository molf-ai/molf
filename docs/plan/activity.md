# Activity: одна система сообщений и прогресса

**Состояние:** решено владельцем 2026-11-08 (D342), в коде нет. Опись
всех нынешних мест — [research/activity/inventory.md](../../research/activity/inventory.md);
макет — страница «Сообщения и прогресс · предложение» на
[холсте](https://claude.ai/artifact/C8k6CWXerv5ZSLEsjBYwFN). Заменяет
раскладку D157 «одно событие — одно место» и уточняет D324, D330. Без
обратной совместимости: релиза не было, переделывается всё, что мешает.

## Зачем

Сейчас molf сообщает о себе в сорока с лишним местах, и каждое нарисовано
по-своему: состояние компьютера — в семи, установка сервера — в трёх видах,
отправка файла — полоской под терминалом, ошибки — красными тостами без
кнопок, оранжевый значит пять разных вещей. Новый вид задачи каждый раз
ищет себе новый угол. Цель — один язык: человек по виду понимает, что ему
делать, и знает, куда смотреть.

## Коротко

Всё, что molf говорит человеку помимо самого терминала, делится по одному
вопросу: **что человеку с этим делать.** Ответов четыре, и у каждого один вид:

| Вид | Что делать | Цвет и значок | Сколько живёт |
|---|---|---|---|
| **Сведение** | ничего | серый, ⓘ | пока верно (ждём связь, есть обновление) — или 5 с тостом |
| **Идёт** | можно смотреть или отменить | синий, кольцо с заполнением | пока идёт; успех виден по результату и молча уходит |
| **Нужны вы** | только вы это решите | оранжевый, △ | пока причина не ушла |
| **Не вышло** | повторить или закрыть | красный, ⊗ | до Retry или × (без действия — тост на 10 с) |

**Дом у всего один — кнопка в верхней полосе окна, справа, перед шестерёнкой.**
Пусто — кнопки нет. Что-то есть — она показывает счётчики по видам, как строка
состояния VS Code показывает «⊗ 0 △ 2»: `◔ 2  △ 1  ⊗ 1`. Если запись одна —
кнопка говорит её словами: «Installing molf on server · 42%». Щелчок открывает
список «Activity»: самое срочное сверху, у каждой строки — что, где (имя
компьютера или сессии), полоска прогресса, если идёт, и кнопки действий.

Остальные места — не «дома», а **отражения той же записи тем же видом**:

- **тост** — когда запись появилась из-за того, что вы сами только что сделали,
  и не вышло (файл не доехал, переименование отказано), или это короткая новость
  («Nothing was recognised»). Тост выпадает из той же кнопки (правый верхний
  угол), несёт те же кнопки (Retry, Open settings), а «Не вышло» с действием
  после закрытия тоста остаётся в списке;
- **на месте, где это чинят или откуда начали**: строка под настройкой в окне
  настроек, карточка на странице компьютера, шаг в диалоге «Add a computer»,
  пустая область окна, когда своих сессий показать нечем. Вид строки — тот же
  компонент, что в списке;
- **системное уведомление** — только когда зовут вас, а вы не смотрите: агенты
  (ждёт, закончил, ошибка) и просьбы программ OSC 9/777, как сейчас. Плюс трей,
  когда ему некуда открыть окно. Больше в систему не идёт ничего — ни прогресс,
  ни ошибки, ни обновления.

**Состояние вещей — не сообщение.** Точка агента, тусклые строки компьютера без
связи, звонок на вкладке, пилюля диктовки у курсора — это свойства самой
сессии, они остаются на ней и в «Activity» не попадают. Задачи (отправка,
установка, обновление, запись) на точку сессии больше не садятся.

**Один цвет — одно значение** во всём molf, окно, трей и телефон:

- синий — идёт работа (агент работает, задача движется, фокус);
- оранжевый — нужны вы (агент ждёт, компьютер просит действия, настройка сломана, звонок программы);
- красный — не вышло, или «осторожно, необратимо»: неудавшаяся попытка, кнопка Stop, включённый микрофон;
- зелёный — готово, и вы ещё не видели (агент закончил ход);
- серый — ждём само, делать нечего.

Отсюда два изменения цвета: точка трея для «закончил, не видели» становится
зелёной (сейчас оранжевая), а сломанный `settings.json` — оранжевым «нужны вы»
(сейчас красный): красный — только у попытки, которая не удалась.

## Как выбиралась структура

Сравнивал три.

**А. Строка состояния внизу окна (Zed, VS Code).** Слева — индикатор
деятельности (у Zed — `activity_indicator`: одна строка самого важного, щелчок —
действие или список), справа — счётчик проблем, уведомления в углу с кнопками.
Привычно разработчику. Но это новая полоса во всю ширину, которая стоит всегда,
а пользуются ею редко; в molf сейчас низа окна нет вовсе, и терминалу каждая
строка дорога. Против принципа «видимое — только частое».

**Б. Всё на своём предмете (то, что сейчас и что предписывал D157 «одно событие —
одно место»).** Состояние компьютера — у компьютера, отправка — у сессии,
проблемы — в верхней полосе. Звучит логично, но именно оно дало кучу: у
компьютера семь мест, потому что «у компьютера» в окне — это и строка внизу
списка, и подвал терминала, и страница настроек, и пикер. Каждый новый вид
задачи ищет себе новый угол; вы оба раза отвергли именно это (полоска под
терминалом, кольцо вместо точки).

**В. Одна кнопка-центр в уже существующей верхней полосе + отражения на месте
починки (выбрано).** Так устроены загрузки в браузерах (кнопка появляется, когда
есть что качать, кольцо прогресса, список с отменой и повтором), центр
уведомлений VS Code (тост — это лишь «всплытие» записи центра, кнопки одни и
те же) и `activity_indicator` Zed (одна строка самого важного). Места в
верхней полосе уже заняты ровно этим — значок «N problems» и копия диктовки;
они сливаются в одну кнопку. Новой полосы нет, в покое окно чище, чем сейчас
(уходит строка компьютера внизу списка).

## Сценарии: сейчас → станет

**Окно в покое.** Сейчас: в покое чисто, но если rednite выключен — внизу списка
вечно висит «rednite · Not connected». Станет: если есть только такое ожидание,
справа вверху тихий серый значок «ⓘ rednite offline»; без забот — ничего.

**rednite лежит, а его сессия открыта** (доска «2a», переделана 2026-11-08 —
строка «Try now» внизу терминала владельцу не понравилась). Это состояние
сессий, а не сообщение, и показывается на самих вещах: строки rednite в
списке тусклые с «offline», на вкладке — «rednite · offline», текст терминала
тускнеет. Отдельной строки в терминале нет. Try now — только в записи
Activity («molf can’t reach rednite. Trying again by itself.»). Связь
вернулась — всё уходит само; не пускает — оранжевая запись «Нужны вы».

**Ставлю molf на новый сервер.** Сейчас: в диалоге «Installing molf there… 42 %»
текстом, после закрытия диалога — тонкая полоска без слов внизу списка,
поповер без процентов, отменить нельзя. Станет: в диалоге шаг с полоской
(тот же вид строки); закрыл диалог — в верхней полосе «◔ Installing molf on
server · 42%»; щелчок — строка с полоской, «18 of 43 MB» и Cancel. Готово —
запись уходит, сессии server появляются в списке. Не вышло — «⊗ Couldn't install
molf on server», ответ ssh под «Details», Try again; тоста нет (вы ждали не у
экрана — кнопка стала красной).

**Бросил скриншот на сессию rednite.** Сейчас: полоска текста под терминалом.
Станет: меньше полусекунды — ничего, путь просто встаёт. Дольше — в верхней
полосе «◔ Sending screenshot.png · 35%»; щелчок — строка «Sending screenshot.png
to rednite · api refactor», полоска, «1.2 of 3.4 MB», Stop. Терминал не
трогается, точка агента остаётся точкой агента.

**Скриншот не доехал.** Сейчас: красный тост без кнопок, где-то в углу, висит до ×.
Станет: из кнопки выпадает тост «Couldn't send screenshot.png to rednite. The
connection was lost; nothing was pasted.» с **Retry**. Закрыли тост — запись
остаётся в списке (кнопка «⊗ 1»), пока не нажмёте Retry или ×. Телефон —
то же: Snackbar с Retry и та же запись.

**На rednite демон другой сборки.** Сейчас: строка внизу списка, поповер,
подвал терминала, карточка в настройках — четыре вида. Станет: кнопка «△
rednite runs another build», в списке — строка и одна кнопка «Restart with this
build». В настройках на странице rednite — та же строка крупнее. Сессии
rednite — как при «лежит»: тусклые, вкладка говорит, в чём дело.

**Свой демон не поднялся / другой сборки на этой машине.** Сейчас: полоса во
всю ширину под верхней полосой (одна причина) или панель вместо терминалов
(другая). Станет: одно и то же — пустая область окна показывает запись
крупно: «molf could not start its sessions» с Open log и Try again, либо
«Another build of molf is running on this computer» с Reopen. Кнопка
вверху считает её как обычно.

**Обновление (на будущее, апдейтера ещё нет).** Скачивание — «◔ Downloading molf
0.5 · 60%», как любая задача. Готово — серое «ⓘ Update ready»: делать ничего не
обязательно, кнопка «Restart molf» в строке; сессии живут (сторожа). Не
оранжевое — оно не требует, а предлагает. В трее в меню — строка «Restart to
update». Сегодняшний случай «обновил через `just switch`, открыл molf» по-прежнему
ничего не показывает (страница «Обновление»).

**Всё сразу.** Едет файл, ставится molf на mac, server не пускает по ключу, в
`settings.json` опечатка, предыдущий файл не доехал. Сейчас: полоска под
терминалом, полоска внизу списка, строка «server · Couldn't sign in», оранжевая
«1 problem», красный тост — пять видов в пяти углах. Станет: одна кнопка `◔ 2
△ 2 ⊗ 1`; список сверху вниз: не вышло → нужны вы → идёт → сведения; у каждой
строки — где и одна-две кнопки.

**Диктовка.** Пилюля у курсора и красный курсор остаются — это сам ввод. Копия
пилюли в верхней полосе и красная точка вместо точки агента уходят: если цель
не видна, запись видна в кнопке «◔ Recording · 0:07» со Stop. Ошибки диктовки —
тосты своего вида (нет микрофона — «Нужны вы» с Open settings).

**Трей.** Точка на значке — только агенты: оранжевая — кто-то ждёт, зелёная — только
«закончил, не видели». Меню как было. Уведомление трея «негде открыть окно»
одно и заменяется, а не копится.

**Телефон** (переделан 2026-11-08 по замечанию владельца: плашка «хост не
пускает» над списком выглядела плохо). Те же записи из того же ядра, в
принятых на Android местах:
- связь пропала — первые секунды (быстрые попытки, D238) только подпись
  «Connecting…» под именем компьютера, как у мессенджеров; список как был:
  короткий сбой не стоит экрана;
- так и не подключился — сессиями не воспользоваться, поэтому экран говорит
  сам: пустое состояние «Can't reach rednite», почему и что проверить,
  Try now и «Choose another computer»; серое, тот же вид, что «нужны вы»
  (переделано 2026-11-08: подпись над обычным списком владелец не заметил
  бы);
- «Нужны вы» о текущем компьютере (не пускает, нужен новый код) —
  пользоваться всё равно нечем, поэтому экран и есть это дело: пустое
  состояние со значком, заголовком «rednite doesn't let this phone in»,
  одной фразой, кнопкой Pair again и «Choose another computer» — как пустая
  область окна;
- связь пропала в открытом терминале — подпись «Reconnecting…» вместо
  отметки агента, терминал и клавиши тускнеют;
- задача — значок в верхней полосе: кольцо прогресса вокруг стрелки (как
  Google Фото кольцом вокруг аватара); нет задач — нет значка; тап — нижний
  лист «Activity» с обычными пунктами Material и одним действием справа;
- не вышло — значок красный и Snackbar с Retry над клавишами; короткие
  новости и отказы — Snackbar вместо системного Toast.
Полоса записи над клавишами остаётся (это ввод); полоса отправки и плашка
«не доехало» уходят.

## Что уходит и сливается (всё по описи)

Окно:

| # | Было | Станет |
|---|---|---|
| W1 | полоса своего демона | пустая область окна (нет сессий) или запись в Activity (сессии есть, переподключаемся) |
| W2, W3 | значок «N problems» + диалог Problems | **слиты в кнопку Activity и её список**; «Details», Dismiss, Open file — в строке |
| W4, W5 | строка под настройкой, точка у раздела | остаются — отражение на месте починки, общий компонент строки |
| W6 | слово + точка у компьютера в настройках | одна точка-цвет вида + слово (точка «уровня условий» уходит) |
| W7 | карточка на странице компьютера | остаётся, тот же компонент крупно |
| W8, W9, W10 | строка компьютера внизу списка, поповер, полоска установки | **убраны**; запись в Activity |
| W11 | строка под терминалом без связи | **убрана**; «offline» на вкладке и тусклый терминал, Try now — в Activity |
| W12 | панель «другая сборка» | пустая область окна, тем же компонентом (вместе с W1) |
| W13–W16 | offline-строка, точка агента, звонок, вспышка | остаются (состояние вещей) |
| W17, W20 | пилюля диктовки, красный курсор | остаются (ввод) |
| W18, W19 | копия пилюли вверху, красная точка цели | **убраны**; запись «Recording» в Activity, пока цель не видна |
| W21 | полоска отправки под терминалом | **убрана**; запись «Идёт» |
| W22 | рамка «Drop to send» | остаётся (решено) |
| W23–W28 | метка Restored, поиск, палитра, пикер, Window N, ссылка | остаются — не сообщения, а подписи интерфейса |
| T1, T3, T13, T15 | отказ демона, копирование, Revoke, Reopen | «Не вышло», тост 10 с, без записи (повторять нечего) |
| T2 | ввод в завершившийся процесс | «Не вышло», тост 10 с |
| T4 | папка на чужой компьютер | «Сведение», тост 5 с (это правило, не сбой) |
| T5 | файл не доехал | «Не вышло» с Retry, тост + запись |
| T6 | ошибки диктовки | нет микрофона, нет ключа, выключено — «Нужны вы» с Open settings; сбой сервиса — «Не вышло» с Retry не нужен (тост 10 с) |
| T7, T8, T16 | ничего не распознано, текст в буфере, Link copied | «Сведение», тост 5 с |
| T9–T12 | не сохранено, Unlock не вышел | «Не вышло», тост в окне, где нажимали |
| T14 | раскладка не сохраняется / не читается | **состояние** `windows.json` — «Нужны вы», в Activity, пока верно |
| T17 | уведомления запрещены / нет сервера | «Нужны вы» с Open System Settings (macOS), на Linux — «Сведение» |
| D1, D2 | шаг и исход в Add a computer | та же запись установки — строкой в диалоге; закрыли диалог — задача живёт в Activity, Cancel |
| D3, D14 | лист вопроса ssh, подтверждения | остаются — это вопросы, а не сообщения |
| D4–D13 | строки в паринге и на страницах настроек | общий компонент строки; уровни — по четырём видам |
| N1–N5 | системные | остаются как есть |

Трей: R1, R3 — как есть; R2 — зелёная точка для «закончил, не видели»; R4 —
одно уведомление с меткой, новое заменяет.

Телефон: P1 — сведения в подстроке; P2 — подпись в полосе для ожиданий,
пустое состояние экрана для «Нужны вы»; P3–P6, P8, P9, P12–P18 — как есть; P7 — Snackbar вместо Toast; P10 —
значок с кольцом в верхней полосе, лист «Activity»; P11 —
Snackbar с Retry + запись в листе.

## Что ещё становится проще

- Три словаря тяжести (`Level`, `status::Kind`, `attention::Mark`) → два с
  разными ролями: **вид записи** (четыре) и **отметка агента** (как была).
- Семь рисовальщиков состояния компьютера → один: слова в одном месте, строка
  одним компонентом.
- Тосты получают кнопки — в `gpui-component` они есть (`Notification::action`),
  патчить ничего не нужно.

## Решено владельцем 2026-11-08

1. Пусто — кнопки Activity нет; появляется, когда есть что показать.
2. Компьютер без сессий и без связи виден только серой записью в
   Activity; строки внизу списка сессий больше нет.
3. Диктовка: копия пилюли в верхней полосе и красная точка цели уходят;
   пилюля у курсора и красный курсор остаются (меняет V5).
4. Красный — только неудавшаяся попытка и «стоп»; сломанный
   `settings.json` — оранжевый «нужны вы» (меняет D324).
5. «Не вышло» без действия — тост на 10 с с паузой под мышью, а не до ×.
6. Телефон получает Snackbar вместо Toast и значок Activity в верхней
   полосе (меняет D324, где Snackbar откладывался).

---

## Устройство в коде

### Модель — одна, в `molf-core`, общая для окна и телефона

```rust
// crates/molf-proto/src/activity.rs — то, что ходит по проводу (условия демона)
/// What the person has to do about it — the one scale every client colours by.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Kind { Note, Progress, Action, Failure }   // Ord = urgency

// Condition { kind: ConditionKind, level: Level, .. }  →  Condition { kind, need: Kind, .. }
// (a condition is only Note or Action; checked where it is made). Level goes.
```

```rust
// crates/molf-core/src/activity.rs
//! Everything molf tells a person beside a terminal's own content: one list
//! of entries, each with what it is about, what the person has to do, and
//! what they can do — as data, so a daemon's condition, a task of this
//! client and a refused call are drawn by the same code on every client.

pub use molf_proto::activity::Kind;

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Scope { App, Host(HostRef), Session(HostRef, SessionId) }

/// Who keeps the entry; a source's entries are replaced as a whole.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Source {
    Link(HostRef),          // how a host stands (was status::of)
    Conditions(HostRef),    // a daemon's conditions (D330)
    Config,                 // this client's own files: settings.json, keymap.json, windows.json
    Upload(BatchId),
    Voice,
    Update,
    Said(u64),              // one-off: a refused call, news
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Life {
    /// As long as its source says so; leaves by itself.
    WhileTrue,
    /// A failure with something to do: until Retry or dismissed.
    UntilDismissed,
    /// A toast and nothing more: 5 s a note, 10 s a failure.
    Brief,
}

/// Whether the person caused it just now: only then does a failure pop up
/// as a toast; what comes from the background only changes the button.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Cause { Person, Background }

#[derive(Clone, Copy, PartialEq)]
pub struct Progress { pub done: u64, pub total: Option<u64>, pub unit: Unit }
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Unit { Bytes, Seconds }

#[derive(Clone, PartialEq)]
pub struct Entry {
    pub source: Source,
    pub scope: Scope,
    pub kind: Kind,
    pub life: Life,
    pub cause: Cause,
    pub what: What,               // typed; words are each client's (t!, strings.xml)
    pub progress: Option<Progress>,
    pub acts: Vec<Act>,           // first is the primary button
    pub seq: u64,
}

/// Every message is a whole variant; facts go into its fields (L3, L4).
#[derive(Clone, PartialEq)]
pub enum What {
    Host(status::Reason),                       // words: today's host-* keys
    Condition(molf_proto::ConditionKind),
    Config(ConfigWhat),                          // settings/keymap/windows.json
    Install { on: HostRef },
    InstallFailed { on: HostRef, said: String },
    Sending { name: String, files: u32, to: HostRef },
    NotSent { name: String, to: HostRef, why: UploadError },
    Recording, Transcribing,
    Voice(VoiceWhat),                            // nothing heard, no microphone, …
    Refused(molf_proto::CallError),
    InputEnded { program: String },
    NotSaved { file: FileRef, why: SaveError },
    UpdateDownloading { version: String }, UpdateReady { version: String },
    // …
}

/// What a button does, as data. Resolved per client in one place; a
/// daemon's remedy becomes an `Act` through today's `Fix::of_daemon` gate
/// (`Need::Here`), so no daemon can reach this client's own files.
#[derive(Clone, PartialEq)]
pub enum Act {
    Retry, Cancel, Dismiss,
    Start, Bring, Reopen, Pair,                  // was status::Action
    OpenLog, OpenFile(FileRef), ShowSetting(About), Set(SetDaemon),
    Unlock, CreateKeyring, ContinueWithoutHistory,
    ShowSession, OpenSystemNotifications, RestartForUpdate,
}

#[derive(Default)]
pub struct Activity { entries: Vec<Entry>, seq: u64, popped: HashSet<(Source, u64)> }

impl Activity {
    /// One entry of a source in place of what it had (a task's progress).
    pub fn put(&mut self, entry: Entry);
    /// A source's whole set in place of the last (a link, a daemon's conditions).
    pub fn set(&mut self, source: Source, entries: Vec<Entry>);
    pub fn clear(&mut self, source: &Source);
    pub fn dismiss(&mut self, source: &Source);
    /// Most urgent first, then newest.
    pub fn list(&self) -> impl Iterator<Item = &Entry>;
    /// What the button shows: counts per kind, the lead entry, the ring.
    pub fn summary(&self) -> Summary;
    /// What a place that shows its own (a setting, a host page, a session's
    /// foot) reads: entries about this scope.
    pub fn about<'a>(&'a self, scope: &'a Scope) -> impl Iterator<Item = &'a Entry>;
    /// Entries to pop up once: every Brief, and a Failure the person caused.
    pub fn toasts(&mut self) -> Vec<Entry>;
}

/// How a host stands — today's `status::of`, now an entry (or none when
/// it is simply connected). `Standing { bar, foot }` goes: placement is the
/// renderer's, not the model's.
pub fn of_link(host: HostRef, link: &Link, listed: bool) -> Option<Entry>;
pub fn of_conditions(host: HostRef, conditions: &[Condition]) -> Vec<Entry>;
```

Почему так, а не иначе:

- **Действия данными, а не замыканиями** — потому что половина записей
  приходит по проводу (условия демона), а телефону нужен тот же список через
  uniffi. Это то, что уже доказало себя в D330 (`Fix`/`Remedy`) — просто на всё.
- **Тост — не отдельный вызов, а следствие** `life`/`cause`. Нельзя «забыть»
  сделать тост или сделать его не того вида: правило в одной функции `toasts()`.
- **Источник заменяет свой набор целиком** — как условия в D330: никаких
  подписок и «снять, когда…»; связь сменила состояние → `set(Link(host), …)`.
- **Слова — по клиенту**, `What` типизирован: `t!` по-прежнему ловит опечатку
  ключа на сборке, гейт каталога видит все сообщения.

Отвергнуто: ключ каталога строкой в записи (теряется проверка `t!`, телефону
нужен свой перевод — та же причина, что в D330); шина событий с подписчиками
(набор заменяется целиком, места читают при отрисовке); отдельная модель
«задач» рядом с «сообщениями» (тогда опять два вида строк и два места).

### Кто кормит

| Источник | Сейчас | Станет |
|---|---|---|
| связь с хостом | `status::of` → `Standing` → 7 мест | `activity::of_link` на каждое изменение связи; установка — `Progress` в той же записи (`LinkState::Installing{done}`) |
| условия демона, файлы окна | `problems::shown` | `of_conditions` + `Config`; `problems.rs` остаётся словами и `Fix`-воротами |
| отправка файлов | `TerminalView.sending`, Kotlin `UiState.sending/sendFailed` | `molf_client::upload::send` получает обратный вызов хода; партия и Retry — в ядре (окно — `Shell`, телефон — `molf-mobile`), Kotlin-копия состояния уходит |
| диктовка | `Shell.voice.active` + 4 рисовальщика | та же фаза кладёт `Recording/Transcribing`; пилюля у курсора читает фазу, как раньше |
| отказы вызовов | `Shell::fail/notice/inform`, `TerminalEvent::Problem` | `Shell::say(Entry)`; `TerminalEvent::Problem` уходит — терминал кладёт запись сам |
| обновление (будущее) | — | модуль апдейтера кладёт `Update…` |

### Рисовальщики — по одному на поверхность

Окно, `crates/molf/src/gui/activity/`:

- `row.rs` — **единственная строка записи** в трёх размерах: `compact` (список,
  тост), `inline` (под настройкой, страница компьютера, диалог —
  заменяет `settings::widgets::status_line` и ручные строки), `large` (пустая
  область окна — заменяет `top_bar::status` и `top_bar::other_build`). Цвет и
  значок вида — одна функция `kind_look(Kind)` (вместо `problems::level_color`,
  `widgets` и трёх функций точек).
- `button.rs` — кнопка в `top_bar` (вместо значка проблем и `voice::badge`).
- `panel.rs` — список-поповер (вместо диалога Problems); команда
  `activity::Toggle` в палитре и в keymap — переназначаемая.
- `toast.rs` — `toasts()` → `gpui_kit` `Notification` с `.action(…)` и `id` по
  источнику (повтор заменяет, а не копит).
- `words.rs` — `What` → слова (сливает `host::status::Status`, слова `problems`,
  `errors::describe_on`).
- `act.rs` — `carry_out(source, act)` — одна точка исполнения (вместо
  `Shell::act_on` и `problems::carry_out`).

Телефон: `molf-mobile` отдаёт `Vec<ActivityEntry>` (uniffi-запись) через
`Listener::activity_changed`, и `fn act(source, act)`. Kotlin:
`ActivityButton` + `ActivitySheet`, подпись компьютера в `TopAppBar`,
`HostEmptyState` (вместо `LineBanner`), `SnackbarHost` (вместо `NoticeToast`).
Уходят `Notice` (enum ядра телефона), `SendingStrip`, `SendFailedBar`,
состояние отправки в `CoreBridge`.

Трей: `Summary` из `attention` как был; цвет точки — по правилу цветов;
`tray/linux.rs::tell` ходит через тот же `notify.rs`, с меткой (заменяет).

### Что удаляется

`Shell::{notices, notice, notice_titled, fail, inform}`, `Notice`,
`TerminalEvent::Problem`; `status::Standing.{bar, foot}`, `status::Kind`
(выводится из вида записи там, где нужно слово «Not connected»/«Action
needed»); `molf_proto::Level`; `sessions::foot` + поповер + полоска установки;
`top_bar::status`, `top_bar::other_build`, значок «N problems»,
`problems::open_dialog`; `voice::badge`, `voice::target_dot`;
`files::sending_strip`; `settings::widgets::status_line`, `settings::dot`;
на телефоне — см. выше.

## Шаги (каждый проверяется сам)

1. **Модель в `molf-core`** — `activity.rs`, `of_link` (перенос тестов
   `status::of` один к одному), `of_conditions`, `summary`, `toasts`. Ничего не
   рисуется. Проверка: юнит-тесты ядра.
2. **Тосты окна из модели.** `Shell::say` вместо `notice/inform/fail`; тосты
   получают кнопки. Проверка: тесты окна, где сейчас `shell.said`, читают
   `shell.activity`; гейт каталога зелёный.
3. **Кнопка и список.** Условия и файлы окна → записи; значок и диалог
   Problems удалены; строки под настройками читают `about(scope)`. Проверка:
   тесты problems/settings, снимок верхней полосы.
4. **Компьютеры.** `of_link` кормит список; строка внизу списка, поповер,
   полоса своего демона и панель другой сборки удалены; пустая область —
   `row::large`, сессия без связи — подпись вкладки и тусклый терминал. Проверка: тесты link/status, живой
   прогон с подменным демоном (offline, other build, installing).
5. **Задачи.** Отправка (обратный вызов `upload::send`), установка (процент в
   записи, Cancel), диктовка (копия и точка цели удалены). Проверка: тесты
   files/voice, живая отправка на rednite.
6. **Цвета и трей.** `kind_look` везде; трей — зелёная точка. Проверка:
   снимки, трей вручную.
7. **Телефон.** Записи через uniffi, Snackbar, пустое состояние, лист;
   отправка — в ядро. Проверка: `xtask mobile-live` на эмуляторе.
8. **Спека и журнал.** Правки `architecture.md` A10b, `settings.md` C3/C19,
   `remote.md` RM11 (заодно снимается противоречие RM11/RM11a), `terminal.md`
   T5a, `voice.md` V5, `tray.md` TR5, `mobile.md` MB9/MB14; страница
   «Уведомления · план (D157)» на холсте помечается заменённой.

На чём держится: `gpui-component` `Notification` умеет действия и замену по
`id` (`vendor/crates/gpui-component/src/notification.rs:347`, `:283`) —
перепроверять при обновлении библиотеки; `molf_client::upload::send` общий
для окна и телефона (D340); условия демона — набор целиком (D330).
