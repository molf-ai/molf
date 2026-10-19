# Демон под менеджером служб

**Состояние:** решено владельцем 2026-10-20 («согласен, вставь самый
лучший вариант»), к релизу — рядом с [установщиками](desktop-release.md).
Вбирает прежний `server-service.md` (предложение 2026-10-11). Не начат.

**Этот файл — задание на реализацию.** Когда шаг сделан и проверен,
описание переезжает в спеку ([daemon.md](../spec/daemon.md) DM1–DM4,
[architecture.md](../spec/architecture.md#где-что-лежит),
[remote.md](../spec/remote.md)), решение — в журнал, строка — из
[README](README.md) и [release.md](release.md), **а этот файл удаляется**.

## Зачем

Сейчас демон запускает себя сам: окно или `proxy` делает
`molf-server daemon`, тот уходит в фон (`fork`/`setsid`) и держит
`daemon.lock` (DM1, DM2). Так живут tmux и screen, и у этого три слабых
места:

1. **После перезагрузки демона нет**, пока не придёт окно. Телефон или
   окно другой машины не застают хост, на который никто не входил.
2. **Упавший демон никто не поднимает.**
3. **Сокет — в `/tmp`, а не по стандарту.** D207 выбрал `/tmp/molf-<uid>`,
   потому что `/run/user/<uid>` удаляется вместе с последней сессией
   пользователя, а демон, отвязанный от ssh, должен её пережить, и
   потому что без systemd `/run/user` нет. Записанная там причина —
   «`XDG_RUNTIME_DIR` разный у окна и у `ssh host cmd`» — неточна: путь
   `/run/user/<uid>` вычисляется из uid без переменной (поправка к D207
   делается этим шагом).

Стандарт платформы — пользовательская служба: так живут pipewire,
gpg-agent, podman (systemd `--user`), на macOS — LaunchAgent. Служба
поднимается при загрузке, перезапускается после падения, пишет журнал
туда, где его ищут, и её runtime-каталог существует, пока она жива.

## Как это выглядит

### Linux — systemd `--user`

- Два юнита в `~/.config/systemd/user/`: `molf.service`
  (`ExecStart=<путь к molf-server> daemon --foreground`,
  `Restart=on-failure`, `WantedBy=default.target`,
  `RuntimeDirectory=molf`, `RuntimeDirectoryPreserve=yes`) — без socket
  activation (см. допущения).
- **Сокет и замок — `/run/user/<uid>/molf/`**, когда демон под службой.
  Путь вычисляется без переменных окружения (`/run/user/<uid>` по uid, как
  `confstr` на macOS) — D207 «один каталог, кто бы ни спросил» сохраняется.
- **Linger** (`loginctl enable-linger`) включается установкой службы:
  без него user manager, а с ним служба, останавливается с последней
  сессией и не стартует до входа. Из активной сессии рабочего стола
  polkit разрешает это самому себе без пароля; по ssh может спросить
  пароль админа — тогда служба ставится, а окно говорит одной фразой,
  что после перезагрузки демон поднимется только со входом.
- Журнал — `StandardError=append:<state>/daemon.log`, тот же файл, что
  сейчас (A9); `journalctl --user -u molf` — тоже видит.
- Нет systemd (Alpine, Void, контейнер, WSL без systemd) — всё как
  сейчас: сам уходит в фон, сокет в `/tmp/molf-<uid>`.

### macOS — LaunchAgent

- `~/Library/LaunchAgents/molf.app.daemon.plist` (идентификатор — от
  `CFBundleIdentifier` `molf.app`): `molf-server daemon --foreground`,
  `RunAtLoad`, `KeepAlive` → `SuccessfulExit=false`,
  `AbandonProcessGroup` (сессии не умирают с заданием),
  `StandardErrorPath` — `~/Library/Logs/molf/daemon.log`. Ставится
  `launchctl bootstrap gui/<uid>`, будится `launchctl kickstart`.
- Сокет остаётся в `/var/folders/…/T/molf-<uid>` — у LaunchAgent нет
  своего runtime-каталога, а `T/` для сокетов и замков безопасен (D292).
- Опыт ветки `resilient` (D185 той ветки, `apple/Mac/su.molf.daemon.plist`,
  `probation.rs`) — материал: там же откат плохой сборки и выход 75 для
  обновления. Переносится только то, что этот файл называет.

### Windows

Не в этом шаге: демон поднимает окно, как сейчас. Задание планировщика
«при входе» — когда понадобится.

### Кто ставит службу и как её найти

- `molf-server service install|uninstall|status` — одна команда на
  обеих системах. Устанавливает юниты/plist с путём к **этому**
  `molf-server`, включает linger, запускает.
- **Окно ставит службу само при первом запуске** установленной сборки,
  если `daemon.json` → `service: true` (умолчание `true`); `false` —
  снимает. Ручку можно найти в Settings → Daemon. Сборки из `cargo run`
  и тесты (каталоги заданы флагами) службу не ставят никогда.
- `molf_client::daemon::ensure` (DM1): служба установлена — не
  `spawn`, а `systemctl --user start molf.service` / `launchctl
  kickstart`, дальше ждёт сокет как сейчас. Не установлена — прежний
  путь.
- `proxy` по ssh на удалённом хосте — так же: служба есть — будит её;
  нет и `service: true` — ставит (молча, кроме вопроса про linger).
- **Путь в юните меняется со сборкой** (Nix: `/nix/store/…`; удалённый:
  `~/.molf/server/<сборка>/`). Окно и `proxy` при входе сверяют путь в
  юните со своим `molf-server`; другой — переписывают юнит и
  `daemon-reload`/`bootout`+`bootstrap`. Замена работающего демона
  другой сборки — по прежним правилам (D223, D286): молча, если пуст,
  с вопросом, если в нём сессии.
- Для NixOS и home-manager — опционально модуль во флейке, который
  кладёт тот же юнит декларативно (`systemd.user.services.molf`); тогда
  `service install` видит чужой юнит и ничего не пишет.

### Что меняется у демона

- `--foreground`: не уходит в фон, замок берёт так же (DM2).
- **Автовыход (DM3) под службой выключен** — служба на то и служба,
  чтобы её застали; как сейчас при `net.enabled`.
- `RUNTIME_DIR` под systemd берётся из `/run/user/<uid>/molf` (systemd
  создаёт его как `RuntimeDirectory`); вне службы — `/tmp/molf-<uid>`.
  Окно ищет так: `/run/user/<uid>/molf/daemon.lock` существует и
  держится — там; иначе `/tmp/molf-<uid>`. Гонку D207 («две правды о
  том, где демон») снимает то, что под службой демон стартует только
  через менеджер, а `ensure` при установленной службе не `spawn`-ит.
- `molf --stop` и Restart в окне: под службой — через менеджер
  (`systemctl --user restart`/`launchctl kickstart -k`), иначе
  `KeepAlive`/`Restart` поднимет демон снова, или наоборот не поднимет
  после явной остановки — `Stop daemon` в трее значит «до следующего
  входа окна», `Restart=on-failure` этого не нарушает.

## Допущения

- **Без socket activation.** Она дала бы старт по первому подключению,
  но демону тогда принимать fd от systemd (`LISTEN_FDS`), launchd
  (`launch_activate_socket`) и отдельно TCP телефона; выигрыш — только
  старт по требованию, а служба и так поднята с загрузки.
- **Linger включаем сами**, не спрашивая отдельно: служба без него не
  выполняет главного обещания. Отказ polkit — не ошибка, а фраза.
- **Умолчание `service: true`** для установленных сборок: без службы
  телефон не застаёт Mac после перезагрузки — то, ради чего шаг.
- `RuntimeDirectoryPreserve=yes`: держатели сессий, если появятся
  ([restore.md](restore.md)), переживают перезапуск службы.

## Проверка

- Слой 1: юнит и plist собираются из пути и каталогов (тексты — снимком);
  `ensure` при установленной службе зовёт менеджер, а не `spawn`;
  каталог runtime под службой — `/run/user/<uid>/molf`.
- Живой, Linux (машина владельца и чистый контейнер с systemd):
  `molf-server service install` → `systemctl --user status molf` active;
  `kill -9` демона — поднят за секунды, окно переподключилось;
  перезагрузка — демон есть до входа (linger), телефон к нему подключается;
  `service: false` — юнит снят, всё работает по-старому.
- Живой, macOS (`ssh laptop`): то же с `launchctl print gui/501/molf.app.daemon`.
- Удалённый хост по ssh: `proxy` ставит службу; после `reboot` хоста окно
  находит демон без нового входа.
- Хост без systemd (контейнер Alpine): всё как до шага.

## Из ветки `resilient`

| что | откуда | берём |
|---|---|---|
| LaunchAgent, `kickstart`, `AbandonProcessGroup` | D185, `apple/Mac/su.molf.daemon.plist` | форму plist |
| откат плохой сборки (`probation.rs`), выход 75 для обновления | D185 | нет — отдельный вопрос, [live-upgrade.md](live-upgrade.md) |
| `PreventUserIdleSystemSleep` | D185 | нет — [keep-awake.md](keep-awake.md) |
