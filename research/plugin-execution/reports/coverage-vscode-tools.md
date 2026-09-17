# Покрытие API плагина: расширения VS Code и инструменты разработчика

Стресс-тест формы из `sdk.md` / `protocol.md` / `design.md`: двенадцать
популярных расширений VS Code и инструментов разработчика положены на наш API
фича за фичей. Списки фич взяты с их README и страниц документации (ссылки в
каждом разделе), не по памяти. Цель — найти дыры, а не подтвердить дизайн;
поэтому в каждом разделе «Чего не хватает» длиннее, чем «На нашем API».

Что считается данностью на входе (из `protocol.md`, «Вырезано после ревизии»):
у представления нет событий `filter`, `sort`, `tab`, `viewport`,
`field-changed`; потолок 10 000 строк на часть с усечением и баннером; строки
лога и вывод процесса в гостя не заходят иначе как кадрами своего процесса;
у гостя нет сокетов; у molf нет редактора; «открыть файл в редакторе» в
`docs/spec/terminal.md` помечено «фаза 2».

Идентификаторы дыр (`G-…`) назначены здесь и сведены в таблицу в конце.

---

## 1. GitLens (части без редактора)

Источник: `gitkraken/vscode-gitlens` README, `help.gitkraken.com/gitlens/gitlens-features`.

### Что делает

- **Commit Graph**: таблица коммитов с дорожками веток (lanes), колонками
  (граф, сообщение, автор, дата, изменения ±), ahead/behind и «unpushed» на
  строке, фильтры (только текущая ветка, скрыть удалённые/теги/стэши,
  приглушить merge), поиск по префиксам `message:`, `author:`, `file:`,
  `change:`, `#sha`, minimap, мультивыбор строк, действия на строке: checkout,
  merge, rebase, cherry-pick, revert, stash, push/pull, создать worktree.
- **Commit Details**: SHA, сообщение, автор, дата, связанный PR, список
  файлов с ±, дифф каждого файла.
- **Repositories / Branches / Remotes / Stashes / Tags / Contributors views**:
  списки с действиями (checkout, compare, fetch, apply/drop stash, delete).
- **Worktrees view**: список worktree с грязным статусом; создать из ветки,
  открыть в новом окне, показать в файловом менеджере, удалить.
- **File History / Line History**: коммиты одного файла; визуальная история —
  bubble chart (автор × время × размер изменения).
- **Search & Compare**: поиск коммитов по паттернам, сравнение двух ссылок с
  диффом; закреплённые результаты.
- **Launchpad**: PR, в которых я участвую, по группам (ready to merge,
  blocked, needs review, …), действия: checkout, merge, open, pin, snooze.
- **Interactive Rebase editor**: drag-and-drop порядок, squash/reword/drop.
- **Autolinks**: Jira/GitHub-ссылки в сообщениях коммитов кликабельны.
- **Git Command Palette**: пошаговые формы для частых команд git.

### На нашем API

**Списки веток, remotes, стэшей, тегов, worktree** — прямое попадание.
Каждый — `ui.list` или `ui.table`, строки по ключу ссылки (`refs/heads/x`,
`stash@{2}`, путь worktree), данные из одного `run` на список:

```rust
cx.process().run(cmd("git").args(["for-each-ref", "--format=%(refname)%00%(objectname)%00%(upstream:track)%00%(committerdate:unix)"]).cwd(&wt))
    .timeout(ms(5_000)).label("git for-each-ref")
    .then(|this, _cx, out| { this.refs.insert(wt, parse(out?.check()?.stdout_text())); Ok(()) });
// render
ui.table(Part::Branches)
    .columns([col("name", m!(c_branch)), col("track", m!(c_track)).chip(), col("date", m!(c_date)).moment()])
    .sort("date", Desc).search().select(Select::Single)
    .facet("kind", m!(f_kind), [("local", m!(local)), ("remote", m!(remote))])
    .actions([act(Act::Checkout, m!(checkout)).key("enter").at(ROW),
              act(Act::DeleteBranch, m!(delete)).danger().confirm(m!(q_delete)).at(ROW),
              act(Act::NewWorktree, m!(worktree_here)).form(Part::WtForm).at(ROW)])
    .rows(refs.iter().map(|r| row(&r.name).cells([text(d!(&r.short)), text(r.track_label()).tone(r.tone()), moment(r.date)]).facet("kind", r.kind())));
```

Обновление — `cx.watch(wt).include([".git/refs/**", ".git/HEAD", ".git/packed-refs"]).default_excludes(false)`
(умолчание вотчера исключает `.git/`, это надо отключать явно) → перезапуск
`run`. Разрушающие действия — `run(..).once(Once::Drop(stash))`.

**Commit Graph** — таблица `ui.table(Part::Graph)` с ключом по SHA, колонки:
сообщение, автор, `moment`, `chip` для «ahead/unpushed». Данные: `git log
--format=%H%x00%P%x00%s%x00%an%x00%ct -n 10000`. Дорожки: посчитать граф в
плагине можно (родители есть), **нарисовать нельзя** — у ячейки только
текст/значок/тон, нет мультистрочной моноширинной графики. Честный вариант
на нынешнем API — ASCII-граф в `ui.log(Part::GraphText).from_file(path)`
после `git log --graph --color=always … > file` (лог переиспользует движок
терминала, цвета ANSI отрисуются), но у такой панели нет строк с
действиями. Мультивыбор строк — `Select::Multi`, `rows` в `Action` несёт
выбранное; cherry-pick диапазона — один `run`.

**Поиск в графе** (`author:`, `file:`, `change:`) не ложится на `.search()`:
поиск хоста ищет в опубликованных ячейках, а `file:` и `change:` —
это `git log -- path` и `git log -S`. Сделать можно формой:

```rust
ui.form(Part::Search, [field::line("q", m!(f_query)).placeholder(m!(q_hint))]).submit(m!(search));
// Submit → this.query = parse(fields.get("q")); run git log --grep/--author/-S/-- path → отдельная часть Part::Results
```

Две строки поиска на одной панели (хостовая и своя) — уродливо, но работает.

**Commit Details** — `ui.detail(Part::Commit(sha)).pair(m!(sha), d!(sha)).copy()
.pair(m!(author), ..).body(Part::Files(sha))`, файлы — `ui.list` с ±-чипами.
**Дифф файла** — `spawn git show --color=always <sha> -- <path>` с
`.output(Sink::Journal)` и `ui.log(Part::Diff).channel(p.channel())`: цветной
дифф в панели, через терминальный движок. Не дифф-вью (нет side-by-side, нет
навигации по hunk), но читается.

**File History** — без редактора нет «текущего файла»; вход —
`field::path("file", ..)` в форме или строка из другого списка. Дальше
`git log --follow -- path` → список. **Visual File History** (bubble chart
автор × время × размер) в `chart` не выразим: `chart` — временной ряд
`push(moment, value)` с `line | area | bars`; можно только «churn по дням»
столбиками — другая картинка.

**Launchpad** — это `examples/gh-prs` плюс группы: `row(pr.id).parent(group)`
или фасет `group`; pin/snooze — `cx.store()`; действия те же (`Checkout`,
`Merge` с `confirm`, `link`). Полностью.

**Interactive Rebase** — единственный архетип с перестановкой это
`ui.list(..).reorder()` + `ViewEvent::Moved { part, key, before }`, и он
подходит. Проблема в другом: `git rebase -i` ждёт, пока «редактор» завершится
с готовым файлом. Плагин не может быть чужим редактором, но может им
притвориться через процесс-заглушку:

```rust
// spawn: GIT_SEQUENCE_EDITOR="sh -c 'cp \"$1\" \"$1.req\"; while [ ! -f \"$1.done\" ]; do sleep 0.2; done; cp \"$1.done\" \"$1\"' --"
cx.process().spawn(cmd("git").args(["rebase", "-i", base]).cwd(&wt).env("GIT_SEQUENCE_EDITOR", SHIM))
    .output(Sink::Journal).tag(Res::Rebase).on_adopt(OnAdopt::Kill).start()?;
cx.watch(wt.join(".git/rebase-merge")).include(["git-rebase-todo.req"]).start()?;
// Watch → прочитать .req → self.todo = lines; render: ui.list(Part::Todo).reorder().actions([Squash, Reword, Drop, Apply])
// Moved/Action → правим self.todo; Act::Apply → molf::fs::write_atomic(".done", todo)
```

Работает, но требует `programs = ["sh"]` и опрос файла — сорок строк на
костыль там, где VS Code просто регистрирует себя как `core.editor`.
**Reword** упирается в тот же трюк ещё раз с `GIT_EDITOR`.

**Git Command Palette** — `HostEvent::Command(Act)` + формы (`field::select`
для веток, `field::line` для имени). Полностью.

**Autolinks** — `act(Act::Jira, ..).link(|r| r.jira_url()).at(ROW)`; хост открывает URL сам.

**Worktrees: «открыть в новом окне»** — у `cx.shell()` есть только `notify`,
`open_url`, `commands_enabled`. Открыть worktree как проект molf нечем.

**Что видит человек при зависании**: `git fetch` через `run(..).timeout(ms(60_000))
.then(..)` — панель жива, процесс виден в инвентаре карточки с «погасить»,
по таймауту `Outcome::TimedOut` → баннер. `git rebase` под `spawn` с меткой —
строка в инвентаре, лог в канале.

### Чего не хватает

- **G-graph-cell** — дорожки графа. (a) Ячейка таблицы с моноширинной
  графикой (или спец-формат `graph` с описанием линий на строку: колонка,
  родители). (b) Обход: ASCII-граф в `ui.log` без действий на строках, или
  таблица без дорожек. (c) Недостающий формат колонки / архетип.
- **G-search-query** — поисковый запрос в плагин. (a) Текст из строки поиска
  как событие, чтобы искать в источнике (`git log -S`, `--author`), а не в
  опубликованных строках. (b) Обход: своя форма рядом с хостовым `.search()`.
  (c) Вырезанное событие `filter`.
- **G-paging** — 100 000 коммитов. (a) Событие «дошли до конца»/окно
  прокрутки, чтобы дослать `--skip`. (b) Обход: кнопка «ещё 10 000» в `.at(PART)`,
  потолок 10 000 на часть всё равно режет. (c) Вырезанное событие `viewport`;
  потолок хоста.
- **G-diff-view** — дифф. (a) Часть «дифф» с hunk-навигацией, side-by-side,
  «открыть файл». (b) Обход: `git show --color` в `ui.log` — читаемо, без
  навигации. (c) Отсутствующий архетип; частично осознанная граница «не редактор».
- **G-open-project** — открыть worktree/проект в molf. (a) `cx.shell().open_project(path)`
  или `open_worktree(path)`. (b) Обхода нет: `open_url("file://…")` откроет
  файловый менеджер, не molf. (c) Недостающий вызов хоста; пересекается с
  ядром (D22: проекты руками).
- **G-open-file** — «открыть файл» из деталей коммита. См. сводку; обход —
  сессия с `$EDITOR` (`sessions().create(cmd(editor).args(["+42", path]))`).
- **G-editor-role** — быть `GIT_SEQUENCE_EDITOR`/`GIT_EDITOR`. (a) Роль
  «редактор файла по запросу внешней программы»: хост даёт бинарь-заглушку,
  который кладёт письмо с путём и ждёт `answer`. (b) Обход: `sh`-заглушка с
  опросом файла, выше. (c) Роль (эскиз `roles` в `protocol.md` как раз это).
- **G-chart-shape** — bubble/scatter. (b) Обход: столбики по дням. (c)
  Недостающая форма `chart`; малозначимо.
- **G-clipboard** — «copy SHA» вне `detail` (в строке таблицы). `pair.copy()`
  есть только у `detail`.

### Вердикт

**В основном**: все списочные представления, Launchpad, палитра команд и
worktree-операции ложатся целиком; граф без дорожек, дифф через ANSI-лог, а
«открыть в окне/редакторе» и интерактивный rebase стоят на костылях.

---

## 2. GitHub Pull Requests and Issues (сторона issues)

Источник: `microsoft/vscode-pull-request-github` README, `code.visualstudio.com/docs/sourcecontrol/github`.

### Что делает

- Issues view с запросами в синтаксисе поиска GitHub (`githubIssues.queries`:
  «My Issues», «Created Issues», «Recent Issues», свои).
- «Start Working on Issue»: ветка по шаблону (`githubIssues.issueBranchTitle`),
  checkout, назначение себя; текущая issue в строке состояния с действиями
  «open on GitHub», «create PR»; «Stop working».
- Создать issue: из вью (+), из выделения, из буфера обмена, из TODO-комментария
  (code action с триггерами `TODO`, `BUG`, `FIXME`, `HACK`, …); редактирование
  описания перед отправкой.
- Hover-карточки на `#123` и `@user`; автодополнение `#` и `@` в редакторе и
  в сообщении коммита; префилл сообщения коммита по `workingIssueFormatScm`.
- Copy GitHub permalink, open on GitHub.
- (PR: авторизация, список, ревью в редакторе, checkout — покрыто `gh-prs`.)

### На нашем API

**Список issues по запросам** — `gh-prs` один в один: `cx.job(fetch_issues, q)`
с GraphQL `search(query:…)`, ETag-guard, `cx.timer().every` пока
`cx.views().any_visible()`. Запросы из настроек: `#[derive(Settings)] struct Cfg { queries: Vec<String> }`;
одна вкладка на запрос — `ui.tabs(Part::Root, cfg.queries.map(|q| tab(Part::Query(q), d!(q))))`.
Число вкладок динамическое, части ключуются данными — допустимо.

```rust
ui.list(Part::Query(q)).search().select(Select::Single)
    .facet("state", m!(f_state), STATES)
    .actions([act(Act::StartWork, m!(start_working)).key("enter").at(ROW),
              act(Act::OpenWeb, m!(open_on_github)).link(|i: &Issue| i.url.clone()).at(ROW),
              act(Act::Edit, m!(edit_labels)).form(Part::LabelsForm).at(ROW),
              act(Act::New, m!(new_issue)).form(Part::NewForm).at(PART)])
    .rows(issues.iter().map(|i| row(&i.id).title(d!(&i.title)).subtitle(d!(&format!("#{}", i.number)))
        .chips(i.labels.iter().map(|l| d!(l))).moment(i.updated)
        .detail(picked == i.id).then(|| Part::Card(i.id.clone()))));
```

**Start working** — два `run` с ключами идемпотентности (`git switch -c` с
`once(Once::Branch(issue))`), затем `write_pr`-подобный job «assign me»;
текущая issue — `cx.store().set("working", ..)` и `ui.status([status::item("issue")
.text(d!(&format!("#{}", n))).action(act(Act::OpenWeb, ..).link(url))])`. Ветка
берётся из `view.context().repo()` — та же логика, что у `gh-prs::checkout`.

**Создать issue** — `ui.form(Part::NewForm, [field::line("title").required(),
field::multiline("body", .., 10), field::select("labels", .., self.labels.clone())])`;
`Submit` → job `POST /repos/{r}/issues`. Метки/milestone для `select` должны
быть уже в состоянии (подтянуты при `Opened`), потому что форма
публикуется в `render`. Мультивыбор в `select` не объявлен (`select(list<choice>)`
— одно значение); метки — несколько `toggle` или строка через запятую.

**Из TODO-комментария** — без редактора «code action» невозможен, но
molf-эквивалент есть: список TODO (см. §9, `rg --json`) с действием
`Act::IssueFromTodo` `.form(Part::NewForm)` at ROW; поле `title` — текст TODO.

**Уведомления GitHub** — `gh api notifications` в job по таймеру, новое →
`cx.shell().notify(Tone::Info, m!(mentioned, title = ..))`, как `announce` в `gh-prs`
с `told` на диске.

**Hover, `#`-автодополнение, префилл коммита** — редактор и SCM-инпут; в molf
коммит делается в терминале. Не ложится по определению.

**При зависании**: job `fetch_issues` — панель жива, «ждёт: job fetch» в
карточке, `cx.cancel_tag(Work::Fetch)` при закрытии панели.

### Чего не хватает

- **G-live-form** — зависимые поля. (a) Смена `repo` в форме должна
  перезагрузить `labels`/`milestones`. (b) Обход: repo из контекста окна, а
  не из поля; либо двухшаговая форма. (c) Вырезанное `field-changed`.
- **G-field-multiselect** — выбор нескольких меток. (b) Обход: набор `toggle`
  (на 40 меток — 40 переключателей) или строка. (c) Недостающий вид поля.
- **G-field-completion** — `@user`/`#123` в `multiline`. (b) Обхода нет. (c)
  Недостающая возможность поля; малозначимо.
- **G-clipboard-read** — «create from clipboard». (a) Прочитать буфер обмена.
  (b) Обхода нет. (c) Недостающий вызов хоста; спорный по приватности,
  должен быть правом.
- **G-editor** (граница) — hovers, completions, code actions, SCM-префилл.

### Вердикт

**В основном**: список, запросы, start/stop working, создание, метки,
уведомления — целиком; всё, что было про редактор, отпадает по границе, а не
по слабости API.

---

## 3. Kubernetes (ms-kubernetes-tools)

Источник: `vscode-kubernetes-tools` README, страница marketplace.

### Что делает

- **Cluster Explorer**: дерево Clusters → Namespaces / Nodes / Workloads
  (Deployments, StatefulSets, DaemonSets, Jobs, CronJobs, Pods) / Network
  (Services, Ingresses, Endpoints) / Storage / Configuration (ConfigMaps,
  Secrets) / CRDs / Helm Releases; «Set as current cluster», «Use namespace».
- Контекстные действия на узле: Describe, Get, **Load** (YAML в редактор),
  Delete (force для pod), Logs / Follow logs (since, tail, container,
  timestamps, wrap), Terminal, Exec, Port forward, Scale, Edit, Watch, Copy name,
  Trigger CronJob, add/delete file в ConfigMap/Secret.
- **Apply / Diff**: применить манифест, показать разницу локального и
  развёрнутого.
- **Helm**: репозитории, установка чартов, scaffolding, template/dry-run, lint,
  package, история релизов и rollback.
- Events (follow/показать), Dashboard, Minikube start/stop, build/run из
  Dockerfile, debug (Go/Java/Node/Python/.NET), «Sync working copy».
- Kubeconfig: несколько файлов, переключение; пути к kubectl/helm/minikube;
  IntelliSense по CRD, линт «нет resource limits».

### На нашем API

**Explorer** — одно `ui.list(Part::Tree)` с `parent`/`lazy`; раскрытие
хранит хост, дети приходят по `ViewEvent::Expand`:

```rust
ViewEvent::Expand { part: Part::Tree, row } => match Node::parse(&row)? {
    Node::Cluster(ctx) => self.fetch(ctx, None, "namespaces", cx),
    Node::Kind { ctx, ns, kind } => self.fetch(ctx, ns, kind, cx),      // kubectl get <kind> -n ns -o json
    _ => {}
}
fn fetch(&self, ctx: &str, ns: Option<&str>, kind: &str, cx: &mut Cx<Self>) {
    cx.process().run(cmd("kubectl").args(["--context", ctx, "get", kind, "-o", "json"]).args(ns.map(|n| ["-n", n])))
        .timeout(ms(20_000)).label(kind)
        .then(move |this, _cx, out| { this.children.insert((ctx, ns, kind), parse_items(out?.check()?)?); Ok(()) });
}
// render: row(Node::Cluster(c)).lazy(); row(Node::Kind{..}).parent(cluster).lazy();
//         row(Node::Res{..}).parent(kind).title(d!(name)).chips([phase]).tone(phase.tone())
```

Живое обновление раскрытых узлов — `spawn kubectl get pods -n ns --watch -o json`
(один JSON-объект на событие; `Framing::JsonLines` не подходит — `kubectl --watch -o json`
печатает многострочный JSON, нужен `--output=jsonpath` в одну строку или
`-w -o json` через `jq -c`). Метка `Res::Watch(ctx, ns, kind)`, `on_adopt Keep`.
Схлопывания узла хост не сообщает — вотч никогда не гасится, кроме как по
`Visible(false)`/`Closed`. Кластер с 50 000 pod'ов в одном пространстве —
потолок 10 000 строк, баннер «показано 10 000 из 50 000», поиск хоста не
найдёт оставшиеся.

**Контекст и namespace** — `field::select` в форме или фасет `Part::Tree`
по namespace; «Set as current» — `run kubectl config use-context` (меняет
`~/.kube/config` человека — так же делает и расширение).

**Describe / Get** — `run kubectl describe` → `ui.log(Part::Describe).from_file(..)`
или в канал журнала процесса (`ui.log(..).channel(p.channel())`): моноширинный
текст, поиск хоста. **Load (YAML)** — то же в лог; редактировать нечем.
**Edit** — `cx.sessions().create(cmd("kubectl").args(["edit", kind, name]))
.tag("k8s-edit", name).reuse()` + `reveal_session`: редактор человека в
вкладке терминала. Это molf-ответ на «edit».

**Logs** — как `docker logs` в примере: `spawn kubectl logs -f --since 1h
--tail 500 -c ctr pod` → `.output(Sink::Journal).ring(cfg.log_lines)` →
`ui.log(Part::Log(pod)).channel(..).follow().search().wrap()`; переключатели
since/tail/container — форма при открытии (`act(Act::Logs).form(Part::LogForm)`).
Выбор контейнера зависит от pod'а — форма публикуется из `render` с
`select` по контейнерам **выбранного** pod'а: `view.selection(Part::Tree)`
читается в `render`, значит работает.

**Terminal / Exec** — `cx.sessions().create(cmd("kubectl").args(["exec", "-it", pod, "--", "sh"]))
.tag("k8s-shell", pod).reuse()` → `cx.view(view).reveal_session(s)`. Полностью.

**Port-forward** — `spawn kubectl port-forward pod 8080:80` с меткой
`Res::Forward(pod, ports)`, `on_adopt Keep`, `.output(Sink::Journal)`; таблица
активных форвардов из `self.forwards` с действием `Stop` → `proc.signal(Term)`.
Слушающий сокет держит `kubectl`, гостю сокет не нужен. Упал — `Exited` →
строка краснеет, `Retry`. После рестарта демона (`cold: true`) — перезапуск
по сохранённому списку из `cx.store()`.

**Scale / Delete / Trigger CronJob / Rollback** — `run` с `.once(Once::Delete(uid))`
и `confirm` на действии; `Scale` — `.form(Part::ScaleForm)` с `field::number(..).int()`.

**Apply / Diff** — `field::path("file")` (файл под `dirs = ["projects"]`) →
`run kubectl diff -f file` → цветной вывод в лог; `Apply` — `run kubectl apply -f`.
Дифф — снова текст ANSI, не дифф-вью.

**Helm** — `helm list -o json`, `helm history -o json`, `helm repo list`, `helm
search repo -o json` → таблицы; `install` — форма (chart, release, namespace,
values-файл через `field::path`); `template`/`dry-run` → лог. Полностью.

**Events** — `spawn kubectl get events -w` в лог. **Dashboard** — `open_url`.
**Minikube** — `run`. **Build/Run из Dockerfile** — `run docker build`, лог.

**Debug** — отладчика в molf нет; максимум — сессия с `dlv attach` через `kubectl exec`.
**IntelliSense по CRD, линт манифестов** — редактор.

**Copy name** — нет буфера обмена вне `detail.pair.copy()`; можно показать
`detail` выбранного ресурса с `.pair(m!(name), d!(name)).copy()` — один
лишний клик.

**При зависании** (API-сервер не отвечает): `run` с таймаутом 20 с → баннер
«kubectl timed out»; `--watch` молчит — панель жива, «нет событий 2 мин»
плагин считает сам таймером (как docker). Порт-форвард висит — виден в
инвентаре с «погасить».

### Чего не хватает

- **G-collapse-event** — нет «узел схлопнут». (a) Событие `collapse`, чтобы
  гасить вотч на скрытых ветках. (b) Обход: вотчить всё раскрытое до
  `Closed`; дорого на десяти namespace. (c) Недостающее событие (вырезано
  вместе с `expansion`-частью `notify`?).
- **G-paging / G-search-query** — большие namespace. См. §1.
- **G-diff-view** — `kubectl diff`. См. §1.
- **G-code-view** — YAML/describe с подсветкой и сворачиванием. (b) Обход:
  лог. (c) Недостающий архетип (или роль `code` у `text` с языком).
- **G-clipboard** — copy name. См. §1.
- **G-open-file** — «Load» в редактор. Обход — сессия с `$EDITOR`/`kubectl edit`.
- **G-json-frames-multiline** — `Framing::JsonLines` не читает `kubectl -w -o json`.
  (a) Обрамление «JSON-документ по балансу скобок». (b) Обход: `jsonpath` в одну
  строку или `sh -c 'kubectl … | jq -c'`. (c) Недостающее обрамление; малое.
- **G-debugger** (граница) — отладчик не в molf.

### Вердикт

**В основном**: дерево, логи, exec, port-forward, helm, apply/diff, scale,
delete — целиком, и терминальные куски (exec, edit) ложатся лучше, чем в VS
Code; не хватает событий схлопывания и запроса, а diff/YAML показываются как
ANSI-текст.

---

## 4. Dev Containers

Источник: `code.visualstudio.com/docs/devcontainers/containers`, `devcontainers/cli`.

### Что делает

- **Reopen in Container**: папка открывается так, что терминалы, задачи и
  расширения работают внутри контейнера; workspace примонтирован.
- **Build / Rebuild Container** (с кэшем и без), **devcontainer.json**: `image`
  / `build` / `dockerComposeFile`, `features`, `forwardPorts`, `appPort`,
  `postCreateCommand` и прочие lifecycle-скрипты, `customizations`,
  `remoteUser`, `mounts`.
- **Features**: подключаемые единицы установки инструментов; IntelliSense в json;
  `defaultFeatures`.
- **Порты**: автоматический форвард по `forwardPorts`, **автодетект**
  «процесс в контейнере открыл порт / в терминале напечатано localhost:3000»,
  ручной «Forward a Port», Ports view (открыть в браузере, метка, приватность).
- **Remote Explorer**: список контейнеров (start/stop/remove), Dev Volumes
  (просмотр томов), **Attach to Running Container**.
- Docker Compose поддержка; dotfiles (`dotfiles.repository`, `installCommand`);
  prebuild, metadata в labels образа; Codespaces.
- **CLI** `devcontainer up | build | exec | read-configuration | features …`.
- Терминал внутри контейнера, `code` CLI внутри, remote settings, Workspace Trust.

### На нашем API

**Build / Up / Rebuild** — `spawn devcontainer up --workspace-folder <root>
[--remove-existing-container]` с `.output(Sink::Journal)`, `group()`, метка
`Res::Up(root)`, `on_adopt Kill`; вывод в `ui.log(Part::Build).channel(..).follow()`;
итог — последняя строка JSON (`{"outcome":"success","containerId":…}`) — читать
`Framing::Lines` кадрами и парсить последний. Прогресс сборки как баннер
`ui.notice(..).progress(..)` невозможен (docker не даёт долю), просто лог.

**devcontainer.json / features** — плагин читает файл (`dirs = ["projects"]`)
и показывает `ui.detail(Part::Config).pair(m!(image), ..).pair(m!(features), ..)`;
`read-configuration` даёт нормализованный JSON. Редактирование — `$EDITOR` в
сессии. Каталог features (`ghcr.io/devcontainers/features/*`) — список из
`devcontainer features …`/HTTP в job, «добавить» — правка json через
`molf::fs::write_atomic`. Правится файл проекта — нормально.

**Терминал в контейнере** — `cx.sessions().create(cmd("devcontainer")
.args(["exec", "--workspace-folder", root, "bash"])).tag("devc", root)`.
Так каждая **своя** сессия плагина живёт в контейнере. Но «Reopen in
Container» означает: **все** новые вкладки этого проекта и **сессии агентов**
(`claude`, `codex`), которые открывает человек через ядро, стартуют внутри
контейнера. У плагина нет способа сказать хосту «для проекта X оборачивай
команду сессии в `devcontainer exec`». Это главная дыра.

**Attach to running container** — `docker ps` → список; действие →
сессия `docker exec -it`. **Remote Explorer / Dev Volumes** — `docker ps -a`,
`docker volume ls`, `docker volume inspect` в таблицы; start/stop/remove как
в `examples/docker`. Полностью.

**Порты, объявленные** (`forwardPorts`) — `devcontainer up` их не форвардит
(это делал VS Code Server). Плагин: `spawn socat TCP-LISTEN:3000,fork,reuseaddr
EXEC:"docker exec -i <id> socat STDIO TCP:localhost:3000"` или `docker`-публикация
при `up` через `appPort`. Слушает `socat` на хосте — процесс с меткой, в
инвентаре. **Ports view** — таблица `self.forwards` с `link("http://localhost:{p}")`
и `Stop`. Ручной «Forward a Port» — форма с `field::number`.

**Автодетект портов** — VS Code парсит вывод терминалов на `localhost:NNNN`
и опрашивает `/proc/net/tcp` в контейнере. Второе — `run docker exec <id> cat /proc/net/tcp`
по таймеру раз в 3 с (уродливо, но работает). Первое требует читать вывод
терминалов человека — граница molf.

**Dotfiles** — `run git clone` + `run install.sh` внутри контейнера; вручную
делается одной цепочкой `then`. **Compose** — `dockerComposeFile` читает сам
CLI. **Prebuild / Codespaces** — вне molf.

**После рестарта демона**: контейнер жив (его держит docker), форварды
(`socat`) — нет; `HostEvent::Started { cold: true }` → перечитать `store`
и поднять форварды заново. Сессии внутри контейнера у демона — по метке.

### Чего не хватает

- **G-session-provider** — обёртка команды сессии для проекта. (a) Роль
  «провайдер окружения сессии»: хост перед созданием любой сессии в проекте X
  спрашивает плагина (запрос с дедлайном), тот возвращает `command`
  (`devcontainer exec …`) и env; человек видит в карточке «сессии проекта X
  идут через devcontainer». (b) Обход: плагин открывает сессии сам, а
  человек должен помнить, что «новая вкладка» ядра — не в контейнере; для
  агентов — вручную `devcontainer exec claude`. Обход половинчатый и опасный
  (агент снаружи контейнера правит файлы, но `postCreate` его не видит).
  (c) Недостающая роль (в `docs/vision.md` роли есть, эта не названа).
- **G-session-output** — автодетект портов из терминала. (a) Кадры хвоста
  сессии в плагин. (b) Обход: опрос `/proc/net/tcp` в контейнере. (c)
  Осознанная граница «плагин не читает чужие терминалы»; для **своих** сессий
  (`sessions.create`) граница выглядит лишней — `tail-channel` уже даёт эти
  строки хосту, но не гостю.
- **G-listen-socket** — форвард порта. (b) Обход: `socat`/`docker`-публикация
  как процесс; ок. (c) Осознанная граница (нет `wasi:sockets`).
- **G-open-project** — «Reopen» подразумевает, что окно переключится в
  режим контейнера; с G-session-provider это уходит.
- **G-open-file** — `devcontainer.json` в редактор. Обход — `$EDITOR` в сессии.

### Вердикт

**Частично**: build/up, exec-терминал, attach, explorer, порты вручную —
целиком; но смысл расширения — «всё дальше происходит в контейнере» — без
роли провайдера сессий недостижим, а плагин, который не может перехватить
создание сессии агента, решает половину задачи.

---

## 5. Test Explorer UI / Jest / раннеры тестов

Источник: `code.visualstudio.com/api/extension-guides/testing`, `docs/debugtest/testing`.

### Что делает

- Дерево тестов (`TestItem`: файл → suite → тест), ленивое раскрытие,
  теги, диапазоны в файле; фильтр по имени, статусу (`@failed`, `@executed`),
  текущему файлу; сортировка.
- Профили запуска: run / debug / coverage; run all, run failed, rerun last,
  запуск одного узла; **continuous run** (авто-перезапуск при изменении файлов).
- Результаты: passed / failed / skipped / errored, длительность, сообщения
  с **expected/actual** и диффом (peek view в редакторе), `appendOutput` с ANSI
  в терминал вывода; Test Results panel с историей запусков.
- Inline: статус в gutter, ошибка поверх строки, кнопки run/debug у теста.
- Coverage view: проценты по файлам, раскраска строк в редакторе.
- «Go to test», «Reveal in explorer»; context menu на узлах; publish-only
  контроллеры (результаты из CI).

### На нашем API

**Дерево** — `ui.list(Part::Tests)` с `parent`; ключи — стабильный id теста
(`file::suite::name`); статус — `tone` + чип; длительность — `.subtitle(span(d))`
(у `list` нет `span`-ячейки, только `moment`; или `table` с `col.span()`).
Обнаружение: `jest --listTests` + `--json` без запуска, `cargo test -- --list --format terse`,
`pytest --collect-only -q`. На 30 000 тестов — потолок 10 000 на часть:
дерево «файл → тесты» с `lazy` у файлов держит под потолком, пока файлов
< 10 000; фасет статуса хоста фильтрует только опубликованное.

**Запуск** — `run`/`spawn` с JSON-репортером и кадрами:

```rust
let p = cx.process().spawn(cmd("jest").args(["--json", "--testLocationInResults", "--outputFile", &json_path, &pattern]).cwd(&root))
    .output(Sink::File(&log_path).cap(mb(cfg.log_mb)))   // живой лог человеку и файл для истории
    .group().tag(Res::Run(run_id)).on_adopt(OnAdopt::Kill).label("jest").start()?;
// cargo: spawn cargo test -- -Z unstable-options --format json → .stdout(Framing::JsonLines): по одному событию на тест, статус обновляется вживую
Event::Proc { proc, event: ProcEvent::Frame(f) } if matches!(proc.tag(), Some(Res::Run(_))) => {
    let ev: CargoTestEvent = serde_json::from_slice(f.bytes())?;
    self.tests.get_mut(&ev.name).map(|t| t.state = ev.state());   // строка патчится по ключу
}
Event::Proc { proc, event: ProcEvent::Exited(exit) } => self.finish(proc.tag(), exit, cx)?,   // jest: прочитать json_path
```

Один тест — `pattern` из `rows` действия `.at(ROW)`; run failed — фильтр по
`self.tests`; rerun last — `store`. Отмена — `proc.signal(Signal::Term)`
(`group()` ради воркеров jest). **Continuous run** — `cx.watch(root).include(cfg.globs)
.debounce(ms(500))` → `run`, ровно как `runner`'s `set_watch`; `jest --watch`
как процесс не годится (интерактивный TTY, читает stdin по клавишам) —
хотя `.stdin()` + `write(b"a")` сработает, свой вотчер честнее.

**Вывод запуска** — `ui.log(Part::Run(id)).channel(p.channel()).follow().search()`,
ANSI от jest отрисуется. **Сообщение о падении** — при выборе теста
`ui.detail(Part::Fail(id)).pair(m!(expected), d!(..)).pair(m!(actual), d!(..)).body(Part::FailText)`;
`FailText` — `ui.text(..).lines(msg.lines().map(|l| line().mono(d!(l))))`, потолок 500
строк; diff expected/actual — плагин считает сам (`similar` компилируется в
wasm) и красит строки `tone`. Stack trace с путями — строки без ссылок;
«перейти» — действие на строке → G-open-file.

**История запусков** — `ui.table(Part::History)` из `cx.store()`, сохранённый
лог — `ui.log(..).from_file(&entry.log).tail(2000)`: это `runner` целиком.

**Coverage** — `jest --coverage --coverageReporters=json-summary` → таблица
файл × %; процент — `col.number()` (формата `percent` у колонки нет, у
`chart` есть). Раскраска строк в редакторе — граница.

**Debug** — `cx.sessions().create(cmd("node").args(["--inspect-brk", "node_modules/.bin/jest", "--runInBand", pattern]))`
+ `reveal_session`; отладчик подключает человек снаружи (Chrome DevTools).
`cargo test` — сессия `rust-gdb`/`lldb`. Это «запустить под отладчиком в
терминале», не «debug one test».

**Inline-результаты, gutter, peek** — граница «нет редактора». **Publish-only**
из CI — job, скачивающий JUnit XML; ложится.

**Триггер по агенту**: раннер, который перезапускает тесты, когда сессия агента
перешла в `Waiting`/`Done` (`Event::Agent`), — фича, которой в VS Code нет,
а здесь она в три строки.

**При зависании**: тест повис — процесс в инвентаре с «погасить», лог живой,
`Act::Cancel`; `run` с `.timeout()`; сам плагин не занят.

### Чего не хватает

- **G-open-file** — go to test, stack trace. Обход — `$EDITOR` в сессии; на
  каждый переход новая вкладка/сессия (с `reuse` — та же).
- **G-diff-view** — expected/actual. Обход — `text` с тонами, до 500 строк.
- **G-text-links** — строки `text`/`log` не кликабельны как `path:line` для
  плагина (терминальные ссылки в `ui.log` — у хоста, обработчик — ядро/фаза 2).
  (a) Действие на строке лога / роль «обработчик ссылок» получает клик. (c)
  Недостающая роль (в vision есть «обработчик ссылок», не спроектирована).
- **G-percent-cell** — формат `percent` у колонки. Малое.
- **G-paging** — 100 000 тестов в плоском фильтре «@failed». Обход — дерево.
- **G-debugger**, **G-editor** — границы.

### Вердикт

**В основном**: дерево, запуск, живые статусы, вывод, история, watch,
coverage-таблица — целиком (это `runner` с JSON-репортером); всё «inline» и
«debug one» — граница, «go to test» — через сессию с редактором.

---

## 6. Task Explorer (spmeesseman.vscode-taskexplorer)

Источник: `spmeesseman/vscode-taskexplorer` README.

### Что делает

- Провайдеры: npm/yarn/composer/pipenv, ant/gradle/maven/make/webpack,
  gulp/grunt, tsc/python/ruby/node/eslint, bash/batch/powershell/nsis,
  `.vscode/tasks.json`; включение/выключение по провайдеру.
- Дерево: по папке проекта → по типу → по файлу задач; до 15 уровней; подгруппы
  по разделителю в имени (`build-dev`, `build-prod`); состояние раскрытия
  сохраняется.
- Коллекции: **Favorites**, **Last Tasks**, **Running Tasks** с живыми значками.
- Run, Run with arguments, Run with no terminal, Stop, Restart, **Pause**;
  открыть файл задачи; открыть терминал задачи; «terminal persistence».
- Exclude/include glob'ы, «Add to excludes» из дерева; авто-обновление по
  изменению файлов; кэш файлов задач; статистика запусков; отчёты.

### На нашем API

Это `examples/runner`, расширенный на провайдеры. **Обнаружение** — по
файлу: `package.json` читается `std::fs` (`dirs = ["projects"]`), `Makefile` —
`run make -pn` (парсер целей), `gulp --tasks --json`, `tasks.json` — файл;
`cx.watch(root).include(["**/package.json", "**/Makefile", "**/gulpfile.*", ".vscode/tasks.json"])`
→ повторное обнаружение с дебаунсом.

**Дерево** — `row(task.id).parent(group)`, группа `provider/file`, подгруппа
по разделителю — ещё один уровень `parent`; раскрытие хранит хост — «состояние
раскрытия сохраняется» бесплатно. **Favorites / Last** — `cx.store()`,
отдельные части-вкладки или фасет; **Running** — `self.running` в таблицу.

**Run** — как в `runner`: `spawn` с `Sink::File` + `ui.log(Part::Run(id)).channel(..).input("stdin")`
(поле ввода → `ViewEvent::Stdin`); «run in terminal» — `cx.sessions().create(cmd)
.tag("task", id).reuse()` + `reveal_session` — это и «terminal persistence».
**Run with args** — `act(Act::RunArgs).form(Part::ArgsForm)`. **Stop** —
`proc.signal(Term)`, эскалация до `Kill` по таймеру `Alarm::Kill(id)` — есть
в `runner`. **Restart** — stop + run. **Pause** — `SIGSTOP`/`SIGCONT`, а в
`signal` только `hup, int, term, kill, usr1, usr2`.

**Открыть файл задачи** — G-open-file (обход — `$EDITOR` в сессии).
**Excludes** — настройки (`HostEvent::Config`). **Статистика** — `store`.

**После рестарта демона**: процессы задач умерли (`cold`), сессии-задачи
нашлись по метке `cx.sessions().list()`.

**При зависании** задачи: лог живой, процесс в инвентаре, `Cancel` в панели.

### Чего не хватает

- **G-signal-stop** — пауза. (a) `signal::stop`, `cont`. (b) Обхода нет
  (`run kill -STOP <pid>` — pid есть в `spawned`; уродливо, обходит хост). (c)
  Недостающее значение в `signal`; одна строка WIT.
- **G-open-file** — открыть файл задачи.
- **G-shell-parse** — задачи из `bash`-скриптов требуют парсер; у гостя есть
  `std::fs`, это не дыра, а работа.

### Вердикт

**Полностью** (минус пауза): раннер и есть этот плагин; всё, что делает
Task Explorer в дереве и в терминале, ложится без обходов.

---

## 7. REST Client (humao.rest-client) / Thunder Client

Источник: `Huachao/vscode-restclient` README, `rangav/thunder-client-support` README.

### Что делает

- `.http`-файлы с `###`-разделителями; Send / Cancel / Rerun last; cURL import,
  copy as cURL; GraphQL; SOAP.
- Ответ: полный / только заголовки / только тело; подсветка; **картинки в
  превью**; сохранить ответ / тело в файл; тайминги (DNS, TCP, first byte,
  download) и размер.
- Переменные: файла, окружения (переключение dev/prod), системные
  (`$guid`, `$timestamp`, `$dotenv`, `$processEnv`, AAD/OIDC-токены, AWS
  подпись), **request variables** (JSONPath/XPath по прошлым ответам),
  **prompt variables** (диалог перед отправкой).
- Auth: Basic, Digest, SSL client cert (PEM/PFX), AAD, AWS Sig v4.
- История 50 запросов; cookie jar; генерация кода (Python, JS, …); прокси.
- Thunder Client: коллекции с папками и порядком, окружения с секретами,
  **collection runner**, scriptless-тесты (assertions, извлечение переменных),
  импорт Postman/Insomnia/OpenAPI, git sync коллекций, CLI.

### На нашем API

**Отправка** — два пути. `cx.net()` даёт метод/URL/заголовки/тело/таймаут/
редиректы, ответ с `status`, `headers`, `text`, `json`, `truncated`; TLS у
хоста. Но `net = [...]` в манифесте **статический allowlist**, а REST-клиент
по определению ходит куда скажут. Второй путь — `curl` как процесс
(`programs = ["curl"]`): Digest, client cert, `--aws-sigv4`, cookie jar
(`-c/-b`), прокси и тайминги (`-w '%{time_namelookup} %{time_connect}
%{time_starttransfer} %{time_total} %{size_download}'`) — всё уже в нём:

```rust
cx.process().run(cmd("curl").args(["-sS", "-i", "--max-time", "30", "-X", &req.method, "-w", "\n\u{1e}%{time_namelookup} %{time_connect} %{time_starttransfer} %{time_total} %{size_download}", &url]).args(headers))
    .stdin(body).timeout(ms(35_000)).once(Once::Send(seq)).label("curl")
    .then(|this, cx, out| { let (raw, timing) = split(out?.check()?.stdout); this.responses.insert(seq, Response::parse(raw, timing)?); Ok(()) });
```

Вывод `run` идёт целиком в память гостя (усечение по потолку `truncated`) —
для 50 МБ ответа нужен `spawn` с `Sink::File` и `ui.log(..).from_file()`.

**Ответ** — `ui.tabs(Part::Resp, [tab(Part::Body), tab(Part::Headers), tab(Part::Timing)])`;
заголовки — `ui.detail(..).pair(k, v).copy()`; тайминги — `pair(.., span(..))`,
размер `bytes(..)`; тело — `ui.log(Part::Body).from_file(&saved).search().wrap()`
(с `jq -C .` перед записью — цветной JSON через ANSI, `sh -c` или `run jq`)
или `ui.text` (500 строк). Картинки — нечем.

**Коллекции / .http-файлы** — парсер `.http` в плагине (`dirs = ["projects"]`),
дерево `row(req.id).parent(file)`; редактирование запроса — форма
(`field::select` метод, `field::line` URL, `field::multiline` заголовки/тело)
или `$EDITOR` в сессии для файла. Порядок в коллекции — `.reorder()` + `Moved`.

**Переменные и окружения** — `cx.store()` + форма; секреты окружения —
`field::secret` → `cx.secrets().set("env/prod/token")`; подстановка в плагине.
**Request variables** — ответы в памяти плагина, JSONPath (`serde_json_path`
компилируется в wasm). **Prompt variables** — `act(Act::Send).form(Part::Prompt)`
с полями из объявленных `{{$prompt x}}`: форма публикуется в `render` по
выбранному запросу — работает. **`$processEnv`** — `wasi:cli/environment` даёт
окружение плагина, не человека; `$dotenv` — файл проекта.

**История** — таблица из `store`, 50 строк, `Rerun` at ROW. **Cancel** —
`cx.cancel_tag(Work::Send)` / `proc.signal`. **Copy as cURL / генерация кода**
— сгенерировать строку легко; отдать её человеку — только `detail.pair(..).copy()`
одной строкой; многострочный сниппет — `ui.text` без копирования.

**Сохранить ответ в файл** — форма с `field::path("to").dir()` + `write_atomic`.
Диалога «Save as» нет, но `field::path` — выбор пути, этого хватает.

**Collection runner** — `cx.job(run_collection, coll)` с `cx.process().run(curl).wait()`
по очереди и assertions в job; результаты — таблица. **Тесты/assertions** —
объявляются формой (`field::select` оператора, `field::line` пути и значения).
**Импорт Postman/OpenAPI** — файл → парсер. **Git sync** — файлы в проекте.

**При зависании** сервера: `run` с `--max-time` и `.timeout` → `TimedOut` →
строка истории с тоном `danger`; `Cancel` в панели.

### Чего не хватает

- **G-net-allowlist** — произвольные хосты. (a) Право «сеть по решению
  человека»: `plugins.<id>.allow` в настройках и/или запрос разрешения на
  первый хост с запоминанием. (b) Обход: `curl` процессом — сеть процессов
  манифест не ограничивает вовсе (что само по себе стоит записать: `programs`
  — «описание, не забор», а `net` — забор; забор с калиткой). (c) Недостающее
  право; уже названо в `sdk.md` как дыра владельцу.
- **G-clipboard** — copy as cURL, сниппеты. (a) `act(..).copy(|r| text)` по
  образцу `link`: хост кладёт в буфер без круга в гостя; многострочно. (b)
  Обход: `detail.pair.copy()` для одной строки. (c) Недостающая форма действия.
- **G-rich-body** — тело ответа: JSON-дерево со сворачиванием, подсветка,
  **картинки**. (b) Обход: ANSI через `jq -C` в `ui.log`; картинок нет. (c)
  Недостающий архетип (`image`) и роль `code(lang)` у `text`.
- **G-run-output-cap** — большой ответ в `run`. (b) Обход: `spawn` + `Sink::File`.
  (c) Не дыра, а правило; отметить в SDK, что `run` — до потолка.
- **G-secret-in-command** — токен в аргументе `curl -H "Authorization: …"`
  попадёт в аудит-строку (аргументы пишутся) — хост вырезает известные
  форматы и значения из `secrets.get`, но собранный из окружения-переменной
  токен он не знает. (a) `cmd.env("X", &secret)` / `.arg_secret(..)` с
  пометкой «не логировать». (c) Недостающая форма у `command`; безопасность.
- **G-field-multiselect / G-live-form** — переключение окружения должно
  пересчитать превью URL; без `field-changed` превью статично.

### Вердикт

**В основном**: отправка (через `curl`), коллекции, переменные, окружения,
история, runner, assertions — целиком; allowlist сети делает «свой» `cx.net()`
непригодным для этой задачи, а просмотр тела — текст без дерева и без картинок.

---

## 8. SQLTools / Database Client

Источник: `mtxr/vscode-sqltools` README (`vscode-sqltools.mteixeira.dev/en/features/` вернул 404).

### Что делает

- Подключения: 30+ драйверов через плагины, мастер подключения, группы,
  пароль в secure storage, connect/disconnect, edit/delete.
- Connection explorer: дерево база → схема → таблицы/представления/функции →
  колонки (тип, ключи); describe table; **show records** (с лимитом);
  generate INSERT; вставить имя в курсор.
- Run query: выделенное / весь файл / текущий блок; несколько результатов —
  вкладки; **грид с пагинацией**, фильтр по результатам, экспорт CSV/JSON,
  копирование ячейки/строки, re-run, open in new tab.
- История запросов; закладки (сохранённые запросы: сохранить/редактировать/
  удалить/выполнить); форматирование SQL; автодополнение; «session files».
- Database Client (cweijan): редактирование ячеек в гриде, редактор строк,
  дизайнер таблиц, дамп/импорт, Redis/Mongo/ES.

### На нашем API

**Драйверы** — у гостя нет сокетов, и чистые Rust-драйверы (`tokio-postgres`,
`mysql_async`) в `wasip2` без `wasi:sockets` не соберутся. Транспорт —
CLI-клиенты: `psql`, `mysql`, `sqlite3`, `usql`; `programs = ["psql", …]`.
Пароль — `cx.secrets().get("conn/<id>")` → `cmd.env("PGPASSWORD", ..)`.
(Тот же вопрос, что в §7: `env` принимает `Secret`?)

**Подключения** — форма (`field::select` драйвер, `line` host/db/user,
`secret` пароль, `number` порт) → `store` + `secrets`; `Submit` без
`field-changed` означает: поля для всех драйверов сразу, а не по выбранному.
**Дерево** — `ui.list(Part::Explorer)` с `lazy` и `Expand`: раскрыл базу →
`psql -Atc "select schema_name …"`, схему → таблицы, таблицу → колонки из
`information_schema`. Кэш в плагине; схлопывание не приходит, кэш не чистится
— допустимо. **Describe** — колонки таблицы в `ui.table`. **Show records** —
`SELECT * LIMIT 200` в грид. **Generate INSERT** — строка в `detail.pair.copy()`.

**Запрос** — вводить нечем, кроме `field::multiline("sql", .., 12)` в форме
(без подсветки и дополнения) или `ui.log(Part::Console).channel(psql.channel()).input("sql")`
— это интерактивный `psql` с полем ввода: `spawn psql` с `.stdin()` и
`Framing::Lines`, `ViewEvent::Stdin { text }` → `proc.write(text + "\n")`, вывод
в кольцо. Честный REPL, результаты — текст `psql`. Файл `.sql` — `$EDITOR` в
сессии, «выполнить файл» — `psql -f`.

**Грид** — `ui.table(Part::Result(n))` с колонками из ответа (`psql --csv` /
`-A -F $'\x1f'`, типы по `\gdesc`), строки по номеру:

```rust
ui.table(Part::Result(n))
    .columns(res.cols.iter().map(|c| col(&c.name, d!(&c.name)).format(c.kind.format())))   // number/moment/text
    .search().select(Select::Multi)
    .actions([act(Act::Next, m!(next_page)).enabled(res.has_more).at(PART),
              act(Act::Prev, m!(prev_page)).enabled(res.offset > 0).at(PART),
              act(Act::Export, m!(export)).form(Part::ExportForm).at(PART),
              act(Act::EditRow, m!(edit_row)).form(Part::RowForm).at(ROW)])
    .rows(res.rows.iter().enumerate().map(|(i, r)| row(res.offset + i).cells(r.iter().map(cell_of))));
```

Пагинация — сам плагин (`LIMIT 1000 OFFSET k`) и кнопки страниц, потому
что окна прокрутки нет; сортировка хоста — только внутри страницы (клик по
колонке не приходит в плагин, `ORDER BY` в источнике не сделать); поиск хоста
— только по странице. NULL — `tone(Dim)`. Копирование ячейки — нечем; строки —
`detail` выбранной строки с `pair(..).copy()` по колонкам.

**Редактирование ячеек** — архетипа нет; `act(..).form(Part::RowForm).at(ROW)`
с формой, полями которой являются колонки строки (форма публикуется в `render`
из выбранной строки) → `UPDATE … WHERE pk = …`. Нужен первичный ключ из
`information_schema`. Один диалог на ячейку вместо клика.

**Экспорт** — `psql --csv -c … > path` (`field::path`), или JSON из плагина
через `write_atomic`. **История / закладки** — `store` + таблица, `Run`
at ROW, `Edit` через форму. **Несколько результатов** — `ui.tabs`.
**Форматирование** — `sqlformat` в wasm, результат в `multiline`… но
поле формы нельзя перезаписать из плагина? `field.value` — да, `value: option<string>`
в спецификации формы публикуется из `render`, а черновик хранит хост — кто
победит, не сказано. Отметить.

**При зависании** (лок в базе): `run psql` с `.timeout(ms(cfg.query_timeout))`
→ `TimedOut`; в панели `Cancel` → `cancel_tag(Work::Query)`; `psql` получает
`SIGTERM`, сервер отменяет запрос.

### Чего не хватает

- **G-paging** — грид. (a) Окно прокрутки или «дошли до конца» + событие
  сортировки, чтобы `ORDER BY`/`OFFSET` шли в источник. (b) Обход: кнопки
  страниц, сортировка только внутри страницы. (c) Вырезанные `viewport`, `sort`.
- **G-sort-event** — часть G-paging, но самостоятельная: без неё сортировка
  по колонке у хоста молча врёт на 1 000 строках из 1 000 000.
- **G-cell-edit** — правка в гриде. (a) Ячейка `editable` + событие
  `CellChanged { part, row, col, value }`. (b) Обход: форма строки. (c)
  Недостающая возможность `table`.
- **G-clipboard** — копировать ячейку/строку/результат.
- **G-code-input** — SQL-редактор. (b) Обход: `multiline` или REPL через
  `log.input`. (c) Граница «не редактор» плюс отсутствие роли `code` у поля.
- **G-live-form** — поля подключения по драйверу.
- **G-sockets** (граница) — драйверы только через CLI.
- **G-form-value-vs-draft** — чей приоритет у `field.value` из `render` и
  черновика хоста (нужно для «форматировать SQL в поле»). Неясность спецификации.

### Вердикт

**Частично**: подключения, дерево, запуск запроса, результаты до страницы,
экспорт, история — работают; грид без сортировки в источнике и без правки
ячеек, а вводить SQL приходится в поле формы или REPL.

---

## 9. Todo Tree

Источник: `Gruntfuggly/todo-tree` README.

### Что делает

- Скан `ripgrep` по workspace (регэксп с `($TAGS)`, теги `TODO/FIXME/BUG`,
  группы тегов, мультистрочные, `- [ ]` в markdown, sub-tags из групп захвата),
  уважение `.gitignore`, include/exclude glob'ы, «Switch scope».
- Дерево: tree / flat / tags-only / grouped by tag; фильтр текстом; скрыть
  папку / показать только папку; `hideTreeWhenEmpty`; сохранение состояния.
- Клик — открыть файл на строке; reveal текущего файла; next/previous в
  редакторе; режимы workspace / open files / current file.
- Подсветка в редакторе, gutter-иконки, overview ruler; иконки и цвета на тег.
- Экспорт (текст/JSON, шаблон пути); refresh; авто-обновление при изменении
  файлов, по таймеру, при смене `HEAD`.
- Строка состояния: всего / по тегам / top-3 / в текущем файле; badge.

### На нашем API

**Скан** — сам `rg` кадрами:

```rust
cx.process().spawn(cmd("rg").args(["--json", "-e", &self.regex()]).args(globs).cwd(&root))
    .stdout(Framing::JsonLines).stderr(Sink::Journal).overflow(Overflow::Stall)
    .tag(Res::Scan(root.clone())).on_adopt(OnAdopt::Kill).label("rg").start()?;
Event::Proc { proc, event: ProcEvent::Frame(f) } if matches!(proc.tag(), Some(Res::Scan(_))) => {
    if let RgMsg::Match { path, line_number, lines, .. } = serde_json::from_slice(f.bytes())? {
        self.next.push(Todo { key: format!("{path}:{line_number}"), tag: tag_of(&lines), text, file: path, line: line_number });
    }
    cx.clean();   // до Exited строки не публикуем
}
Event::Proc { proc, event: ProcEvent::Exited(_) } if matches!(proc.tag(), Some(Res::Scan(_))) => self.todos = take(&mut self.next),
```

Повторный скан с той же меткой возвращает живой (`adopted`) — дедупликация
бесплатно. **Дерево** — `ui.list(Part::Todos)` с `parent`: по файлу
(`row(file)` + дети), по тегу (`row(tag)` + дети) — режим из настроек или
переключатель `act(..).on(bool)`; flat — без `parent`. Фильтр текстом —
`.search()` хоста; по тегу — `.facet("tag", ..)`. Скрыть папку — `store` + фильтр
в `render`. **100 000 TODO** (монорепа): потолок 10 000 на часть — дерево по
файлу с `lazy` держит; flat-режим усечётся с баннером.

**Клик → файл:строка** — G-open-file. Обход: `act(Act::Open).key("enter").at(ROW)` →
`cx.sessions().create(cmd(&cfg.editor_bin).args([format!("+{line}"), file]).cwd(root)).tag("todo-edit", "1").reuse()`
+ `reveal_session`. Работает для vim/emacs/`hx`, вкладка редактора одна.

**Авто-обновление** — `cx.watch(root).include(["**/*"]).debounce(ms(1_000))` →
пересканировать; или точечно `rg` по изменённым путям и патч строк только
этих файлов (дёшево). По `HEAD` — `.default_excludes(false).include([".git/HEAD"])`.
По таймеру — `every`.

**Строка состояния** — `ui.status([status::item("todo").icon(icon::CHECK).text(m!(todo_count, count = n))])`;
«в текущем файле» — нет текущего файла; есть `view.context().cwd()` — можно
«в текущем каталоге».

**Экспорт** — `write_atomic` по шаблону из настроек. **Иконки/цвета на тег** —
`icon::*` закрытый словарь, `Tone` — шесть значений; `TODO` синим, `FIXME`
красным — да, «свой цвет `#80FF00`» — нет.

**Подсветка в редакторе, gutter, next/previous** — граница.

### Чего не хватает

- **G-open-file** — суть плагина. Обход через сессию с редактором.
- **G-paging** — flat на 100 000.
- **G-icon-vocab** — свои значки/цвета на тег. (b) Обход: тон. (c) Осознанно
  закрытый словарь; малое.
- **G-command-context** — «в текущем файле» — понятия нет; «в cwd активного
  окна» есть только у панели, у плагина без панели — нет (см. сводку).

### Вердикт

**В основном**: скан, дерево, фильтры, вотч, статус, экспорт — целиком; клик
по TODO ведёт в сессию с редактором вместо «открыть на строке».

---

## 10. Project Manager (alefragnani.project-manager)

Источник: `alefragnani/vscode-project-manager` README.

### Что делает

- Сохранить папку/workspace как проект (имя предлагается), `projects.json`
  руками; список и переключение (то же окно / новое окно); favorites.
- Теги, фильтр по тегам, сортировка (порядок / имя / путь / недавние),
  группировка по виду.
- Авто-обнаружение Git / Mercurial / SVN / VS Code workspace / любых папок по
  glob'ам в `baseFolders` с глубиной и ignore; кэш; symlink'и.
- Боковая панель (Favorites, Git, …), строка состояния с текущим проектом
  (клик — открыть в новом окне), vim-навигация по списку.
- Remote (SSH/WSL/containers/Codespaces), профили VS Code, пометка
  недействительных путей, API для других расширений.

### На нашем API

В molf список проектов — **ядро** (D22: «проекты руками, сессии свободные»).
Плагин может показать список: `ui.list(Part::Projects)` из `store`, теги —
`.facet("tag")`, фасет по виду (`git`/`hg`/`svn`), сортировка — `table` с
`.sort(..)`, favorites — `store`; **авто-обнаружение** — job, обходящий
`baseFolders` через `std::fs` — если они под `dirs`; `~/src` проектом не
является, а `dirs = ["projects"]` — это корни проектов. Обход: `run fd -H -t d
'^\.git$' ~/src --max-depth 3` — процессу манифест каталоги не ограничивает,
вывод — текст. (Опять: `dirs` — забор для гостя, процесс через него шагает.)
«Недействительный путь» — `Path::exists()` — тот же вопрос доступа.

**Переключение** — единственное, ради чего плагин существует — нечем:
ни `open_project`, ни «новое окно». **Добавить в проекты molf** — API
ядра для плагина нет. **Строка состояния с текущим проектом** —
`ui.status` из `view.context().project_root()` — но у плагина, у которого
нет панели, нет `view`; строка состояния объявляется через `ui.status`, а
`render` зовут только для представлений. Плагин без панели не имеет строки
состояния? В `design.md` сказано «элемент полосы состояния это `ui.status`» —
для плагина без панели неясно, откуда придёт `render`.

### Чего не хватает

- **G-open-project** — открыть/переключить проект (в этом окне, в новом).
  (a) `cx.shell().open_project(path, Window::Current | New)` + право. (b) Обхода
  нет. (c) Недостающий вызов хоста; граничит с «нет управления окнами».
- **G-projects-api** — читать/пополнять список проектов ядра. (a)
  `cx.projects().list()/add(..)/tag(..)`. (b) Обход: параллельный список в
  `store`, который человек видит дважды. (c) Недостающий ресурс хоста;
  спорно по принципу минимализма — может быть, ядро само делает
  авто-обнаружение по настройке `projects.scan`.
- **G-dirs-scope** — `baseFolders` из настроек. (a) `plugins.<id>.dirs` в
  настройках с подтверждением, как `allow` для сети. (b) Обход: `fd`/`find`
  процессом. (c) Недостающее право; та же калитка, что G-net-allowlist.
- **G-window-control** (граница) — «в новом окне».
- **G-statusless-plugin** — статус-элемент у плагина без панели: неясность
  (`render` без представления).

### Вердикт

**Нет**: плагин может собрать список, но не может ни переключить проект, ни
дополнить список ядра; всё полезное здесь — задача ядра или недостающих
вызовов `shell`.

---

## 11. Bookmarks (alefragnani.bookmarks)

Источник: `alefragnani/vscode-bookmarks` README. «Место» = `file:line`.

### Что делает

- Toggle / toggle labeled на строке; label виден рядом со строкой; jump
  next/previous (с циклом), list в текущем файле, list из всех файлов.
- Боковая панель по файлам; multi-root; иконки в gutter/overview ruler.
- Select all bookmarked lines; expand/shrink selection к закладке.
- Clear в файле / везде; сохранение между сессиями; `.vscode/bookmarks.json`
  в проекте; экспорт в Markdown; sticky (закладка едет с правками строки).
- Remote; multi-cursor; контекстные меню.

### На нашем API

**Хранилище** — `cx.store()` или `.vscode/bookmarks.json` через `write_atomic`
(`dirs = ["projects"]`) — совместимый формат, значит команда в VS Code и molf
делит закладки. **Панель** — `ui.list(Part::Marks)` с `parent = file`,
`row(key).title(d!(label)).subtitle(m!(at_line, line))`; clear — действия с
`confirm`; экспорт — `write_atomic`. **Добавить** — форма `field::path("file")`,
`field::number("line").int()`, `field::line("label")`: закладку набирают руками.
Это и есть проблема: «toggle на строке» подразумевает курсор, а курсора в
molf нет. Ближайшее к курсору — ссылка `path:line` в терминале, по которой
человек кликнул / которая под курсором; ядро их распознаёт (`terminal.md`,
фаза 2), плагину не отдаёт.

**Jump** — G-open-file: сессия с `$EDITOR +line`. **Next/previous** — в
списке, `key("j")`… клавиши действий — только на панели с фокусом; глобальная
горячая клавиша — команда манифеста `HostEvent::Command(Act::Next)` → открыть
следующую закладку в редакторе-сессии. Работает.

**Sticky, gutter, selection** — граница.

### Чего не хватает

- **G-place-from-terminal** — «место» из терминала. (a) Команда манифеста
  с контекстом получает не только `cwd`/`session`, но и «ссылку под
  курсором / последнюю распознанную ссылку» (`path:line`) и выделение. (b)
  Обход: ввод руками. (c) Недостающее поле контекста; связано с ролью
  «обработчик ссылок» из vision и с фазой 2 распознавания путей.
- **G-open-file** — jump.
- **G-command-context** — команда `toggle` у плагина без панели должна знать
  текущее окно (cwd, сессия). `HostEvent::Command(Act)` контекста не несёт;
  `context = "view"` требует представление. (a) `HostEvent::Command { id,
  context: Option<Context> }` — контекст сфокусированного окна всегда. (c)
  Недостающее поле события.
- **G-editor** (граница) — sticky, gutter, selection.

### Вердикт

**Частично**: список именованных мест с открытием в редакторе-сессии —
да; два действия, из-за которых плагин ставят (toggle на строке и jump с
курсора), без источника «места» из терминала не собрать.

---

## 12. Error Lens / панель Problems (агрегация диагностики из CLI)

Источник: `usernamehw/vscode-error-lens` README; модель Problems/problem matchers VS Code.

### Что делает

- Inline-текст диагностики на строке, подсветка строки, gutter-иконки,
  шаблон сообщения (`$message $severity $source $code`).
- Строка состояния: счётчики по уровням и текущее сообщение.
- Фильтры: уровни, по источнику/правилу (`eslint(padded-blocks)`), по
  тексту, по glob'у файлов, по workspace; `followCursor`; задержка; `onSave`.
- Команды: найти проблему в браузере, открыть правило линтера, выключить
  строку комментарием, exclude problem.
- Problems panel (ядро VS Code): агрегация от расширений (LSP) и от задач с
  problem matchers (`$tsc`, `$eslint-stylish`, `$rustc`, свои регэкспы,
  `background` matchers для watch-режимов), группировка по файлу, фильтр,
  клик — на строку.

### На нашем API

Это `examples/lsp-diag` с процессами вместо LSP. **Источники** — по одному
процессу на инструмент с меткой `Res::Tool(name)`:

```rust
// cargo: одна строка JSON на сообщение
cx.process().spawn(cmd("cargo").args(["check", "--message-format", "json-diagnostic-rendered-ansi"]).cwd(&wt))
    .stdout(Framing::JsonLines).stderr(Sink::Journal).tag(Res::Tool("cargo")).on_adopt(OnAdopt::Kill).start()?;
// tsc --watch: блоки текста, парсер с состоянием в плагине (Framing::Lines), "Found N errors" — конец блока
// eslint -f json: run с таймаутом, весь JSON в then
// свой matcher: регэксп из настроек (crate regex в wasm) по Framing::Lines
Event::Proc { proc, event: ProcEvent::Frame(f) } => match proc.tag() {
    Some(Res::Tool("cargo")) => if let Some(d) = cargo_diag(f.bytes())? { self.pending.entry(d.file.clone()).or_default().push(d) },
    Some(Res::Tool("tsc")) => self.tsc.feed(f.bytes()).map(|batch| self.replace("tsc", batch)),
    _ => {}
}
Event::Proc { proc, event: ProcEvent::Exited(_) } if proc.tag() == Some(Res::Tool("cargo")) => self.replace("cargo", take(&mut self.pending)),
```

Запуск — `cx.watch(wt).include(["**/*.rs", "**/*.ts"]).debounce(ms(500))` →
перезапуск инструментов (тот же тег = адоптирован живой; надо `signal` +
заново). Второй триггер — **агент закончил ход** (`Event::Agent(State::Waiting)`,
импорт `agents`): проверка после каждого хода агента — molf-родное.

**Панель** — `ui.list(Part::Diags)` с `parent = file`, `facet("severity")`,
`facet("source")` (cargo/tsc/eslint), `.search()`, `tone` по уровню, чип с
кодом правила; exclude по glob/правилу — настройки + фильтр в `render`.
Строка состояния — `ui.status` со счётчиками. `cargo` с `rendered-ansi` —
подробный текст диагностики → `ui.log(Part::Rendered).channel(..)` или `text`.
**Открыть на строке** — G-open-file, обход `$EDITOR`. **Открыть правило в
браузере** — `link(|d| rule_url(d))`. **Найти проблему в браузере** — `link`.

**Inline, gutter, followCursor, «выключить строку комментарием»** — граница.

**Что было бы лучше VS Code**: диагностика из сессии агента — агент сам
запускает `cargo build` в своей вкладке, а плагин хотел бы эти строки —
G-session-output. Обход — свой параллельный `cargo check` (дважды компиляция).

**При зависании** `tsc --watch`: процесс молчит — панель показывает
последний снимок, «устарело с …» плагин рисует сам по `moment`; в
инвентаре — «погасить».

### Чего не хватает

- **G-open-file** — клик по проблеме.
- **G-session-output** — читать вывод сессии агента/человека, чтобы не
  запускать сборку второй раз. (a) Кадры хвоста для своих сессий или
  роль «problem matcher» у ядра: хост прогоняет регэкспы по выводу сессии
  и отдаёт плагину совпадения (не байты). (b) Обход: параллельная сборка.
  (c) Осознанная граница; вариант с матчером у хоста границу не нарушает
  (гость видит совпадения, не терминал).
- **G-editor** (граница) — inline и gutter.

### Вердикт

**В основном**: агрегация, дерево, фасеты, статус, вотч, ссылки на правила
— целиком; редакторная половина — граница; повторная сборка вместо чтения
терминала — цена границы.

---

## Сводная таблица

| # | плагин | вердикт | дыры |
|---|---|---|---|
| 1 | GitLens (без редактора) | в основном | G-graph-cell, G-search-query, G-paging, G-diff-view, G-open-project, G-open-file, G-editor-role, G-clipboard, G-chart-shape |
| 2 | GitHub Issues | в основном | G-live-form, G-field-multiselect, G-field-completion, G-clipboard-read, G-editor |
| 3 | Kubernetes | в основном | G-collapse-event, G-paging, G-search-query, G-diff-view, G-code-view, G-clipboard, G-open-file, G-json-frames-multiline, G-debugger |
| 4 | Dev Containers | частично | G-session-provider, G-session-output, G-listen-socket, G-open-project, G-open-file |
| 5 | Test Explorer / Jest | в основном | G-open-file, G-diff-view, G-text-links, G-percent-cell, G-paging, G-debugger, G-editor |
| 6 | Task Explorer | полностью | G-signal-stop, G-open-file |
| 7 | REST Client / Thunder | в основном | G-net-allowlist, G-clipboard, G-rich-body, G-run-output-cap, G-secret-in-command, G-live-form, G-field-multiselect |
| 8 | SQLTools / Database Client | частично | G-paging, G-sort-event, G-cell-edit, G-clipboard, G-code-input, G-live-form, G-sockets, G-form-value-vs-draft |
| 9 | Todo Tree | в основном | G-open-file, G-paging, G-icon-vocab, G-command-context |
| 10 | Project Manager | нет | G-open-project, G-projects-api, G-dirs-scope, G-window-control, G-statusless-plugin |
| 11 | Bookmarks | частично | G-place-from-terminal, G-open-file, G-command-context, G-editor |
| 12 | Error Lens / Problems | в основном | G-open-file, G-session-output, G-editor |

Итог: полностью 1, в основном 7, частично 3, нет 1.

## Все найденные дыры

Отсортировано по числу задетых плагинов. В скобках — вид дыры.

| id | вид | плагинов | что нужно | предложение |
|---|---|---|---|---|
| **G-open-file** | вызов хоста / фаза 2 | 9 (1, 3, 4, 5, 6, 9, 11, 12 + 2 через TODO) | открыть `path:line` в редакторе человека | `cx.shell().open(path, line)`: хост знает `$EDITOR`/настройку, открывает сессией с `reuse` по пути или отдаёт внешнему редактору. Обход сегодня (сессия с редактором из настроек плагина, как в `lsp-diag`) размножает знание о редакторе по плагинам. Первая роль/вызов `shell` на заморозку, а не фаза 2 |
| **G-paging** (+ **G-sort-event**) | вырезанные события `viewport`, `sort` | 6 (1, 3, 5, 8, 9) | большие наборы: дослать хвост, `ORDER BY`/`--skip` в источнике | вернуть одно событие `more { part, after: key }` (хост шлёт, когда прокрутка дошла до низа опубликованного) и `sort { part, column, asc }` как **подписку по `notify`**, как `selection`: кто не подписан — ничего не платит. Потолок 10 000 остаётся, но становится окном, а не обрывом |
| **G-clipboard** | форма действия | 6 (1, 3, 7, 8 + 2 чтение, 11) | скопировать текст (в т.ч. многострочный) со строки/части | `act(..).copy(\|r\| text)` по образцу `.link(..)`: хост копирует без круга в гостя; `pair.copy()` остаётся частным случаем. Чтение буфера (Issues «from clipboard») — отдельное право, спорно |
| **G-diff-view** / **G-code-view** / **G-rich-body** | архетип | 5 (1, 3, 5, 7, 8) | дифф с hunk-навигацией, код/YAML/JSON с подсветкой и сворачиванием, картинка | не архетип «дифф»: `ui.log` уже рисует ANSI от `git diff --color`/`jq -C`, и это покрывает 80 %. Добавить роль `code(lang)` у `text` (подсветка у хоста, tree-sitter уже в GPUI-стеке) и `image` как отдельный маленький интерфейс — только если найдётся второй потребитель картинок |
| **G-search-query** | вырезанное событие `filter` | 4 (1, 3, 8, 9) | текст поиска в плагин для поиска в источнике | подписка `notify::search` → `ViewEvent::Search { part, text }` с дебаунсом у хоста; хост при подписке **не** фильтрует сам. Одна строка поиска вместо двух |
| **G-live-form** (+ **G-field-multiselect**, **G-field-completion**) | вырезанное `field-changed`; виды полей | 4 (2, 3, 7, 8) | зависимые поля, несколько значений, дополнение | `field-changed` не возвращать; вместо него `field::select(..).depends_on("driver")` с вариантами по значению — статически в спецификации формы; `field::multiselect`. Дополнение — нет |
| **G-command-context** | поле события | 3 (9, 10, 11) | команда плагина без панели знает cwd/сессию/worktree активного окна | `HostEvent::Command { id, context: Option<Context> }` всегда; `context = "view"` в манифесте перестаёт требовать панель |
| **G-open-project** (+ **G-projects-api**) | вызов/ресурс хоста | 3 (1, 4, 10) | открыть проект/worktree в molf; читать и пополнять список проектов | `cx.shell().open_project(path)` с правом; список проектов — **не** отдавать плагинам, а дать ядру `projects.scan` по настройке (минимализм: авто-обнаружение — одна настройка, не плагин) |
| **G-session-output** | осознанная граница | 3 (4, 11, 12) | строки из терминала человека/агента (порты, места, диагностика) | границу держать; но хост уже разбирает вывод сессий на ссылки (фаза 2) — дать плагину **совпадения**, не байты: роль `matcher` (регэкспы в манифесте, хост шлёт `{ session, path, line, captures }`). Закрывает 4, 11, 12 без чтения терминала |
| **G-dirs-scope** / **G-net-allowlist** | право | 3 (7, 10 + 9 для сканов вне проекта) | каталоги и хосты по решению человека, не манифеста | `plugins.<id>.allow.net` и `.dirs` в настройках, подтверждение на первый доступ. И записать наблюдение: процесс (`curl`, `fd`) обходит оба забора — либо забор и для процессов (cwd, аргументы-пути), либо честно назвать `net`/`dirs` границей **гостя**, а не плагина |
| **G-session-provider** | роль | 1 (4), но ключевая для molf | обернуть команду каждой сессии проекта (`devcontainer exec`, `nix develop`, `ssh`) | роль «окружение сессии»: запрос `{ project, command } → command` с дедлайном; несколько претендентов — выбирает человек. Ровно та форма ролей, что в эскизе `protocol.md`; и та самая «самая требовательная к задержке» роль для проверки |
| **G-editor-role** | роль | 1 (1), + 3 (`kubectl edit` без сессии) | быть `GIT_EDITOR`/`EDITOR` для внешней программы | роль «редактор по запросу»: хост даёт бинарь-заглушку, письмо `{ path }`, `answer` по готовности. Заменяет `sh`-костыль с опросом файла |
| **G-cell-edit** | возможность `table` | 1 (8) | править ячейку в гриде | `col(..).editable()` + `ViewEvent::CellChanged`; до появления второго потребителя — форма строки |
| **G-collapse-event** | событие | 2 (3, 8) | гасить вотчи на схлопнутых узлах | `notify::expansion` уже объявлен флагом — досылать `Collapse { part, row }` под ним |
| **G-place-from-terminal** | поле контекста | 1 (11) | `path:line` под курсором/последняя ссылка | часть роли `matcher` (G-session-output) или поле `Context.link` |
| **G-graph-cell** / **G-chart-shape** / **G-percent-cell** / **G-icon-vocab** | форматы | 1–2 каждая | дорожки графа, bubble chart, `%`, свои значки | `percent` у колонки — да (одна строка); граф, bubble и свои значки — нет до второго потребителя |
| **G-signal-stop** | значение `signal` | 1 (6) | `SIGSTOP`/`SIGCONT` | добавить `stop`, `cont` |
| **G-secret-in-command** | форма `command` | 2 (7, 8) | секрет в env/аргументе процесса без следа в аудите | `cmd.env_secret(k, &Secret)`, `.arg_secret(&Secret)`: хост подставляет и не пишет |
| **G-json-frames-multiline** | обрамление | 1 (3) | JSON-документы, не строки | `Framing::JsonDocs` (по балансу скобок) или оставить `jq -c` |
| **G-text-links** | роль / событие | 1 (5), + 12 | клик по `path:line` в `ui.log`/`text` доходит до плагина | покрывается G-open-file (хост открывает сам) — плагину клик не нужен |
| **G-run-output-cap**, **G-form-value-vs-draft**, **G-statusless-plugin** | неясности документа | 1–2 | потолок `run`; приоритет `field.value` против черновика; `ui.status` у плагина без `render` | записать в `sdk.md`: `run` — до потолка, дальше `spawn` + `Sink::File`; черновик хоста побеждает до `reject`/пересоздания части; статус без панели — `cx.shell().status([..])` |
| **G-listen-socket**, **G-sockets**, **G-window-control**, **G-editor**, **G-debugger** | осознанные границы | 1–7 | слушающий сокет, драйверы БД, «в новом окне», редактор, отладчик | держать. Обходы: `socat`/`kubectl` процессом, CLI-клиенты, сессия с `$EDITOR`. Записать в `design.md` явно, что «нет сокетов» означает «драйверы БД — только CLI», чтобы автор не узнал это на третий день |

## Что из этого стоит принять до заморозки

Три вещи задевают больше половины списка и стоят по одной функции каждая:
`shell.open(path, line)` (G-open-file), `act.copy` (G-clipboard) и
`Command { context }` (G-command-context). Две подписки — `more`/`sort` и
`search` — возвращают вырезанное, но как **подписку**, а не как обязательный
поток: тот, кто не просил, не платит, и «ни одна из пяти задач не
подписалась» перестаёт быть аргументом, потому что три из двенадцати
подписались бы. Роли — провайдер сессии (Dev Containers) и матчер вывода
(Problems, Bookmarks, порты) — это ровно те два запроса, на которых имеет
смысл проверять эскиз `roles` из `protocol.md`: первый требователен к
задержке, второй — к объёму.

Что подтвердилось: процессы с метками, `Expand`-дерево, `ui.log` на канале,
`sessions().create` + `reveal_session`, `store`, `once` и формы закрывают
всё «терминальное» лучше, чем VS Code, — exec в pod, `kubectl edit`, задачи в
своей вкладке, REPL к базе через `log.input` не потребовали ни одного обхода.
