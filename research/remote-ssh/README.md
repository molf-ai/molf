# Удалённые компьютеры по SSH: сервер, окружение, несколько окон

**Вопрос.** План remote (теперь [spec/remote.md](../../docs/spec/remote.md)) держался на
трёх догадках: что демон, отвязанный от ssh-сессии, теряет свой
runtime-каталог; что окружение `ssh host cmd` надо чинить login-оболочкой;
что `molf-server` соберётся статически под musl. И на одном открытом
вопросе: как вести себя, когда одну сессию показывают несколько окон.

**Статус:** исследование 2026-10-11 — по чтению кода systemd и
референсов и одной пробной сборке. Живой проверки на чужом сервере нет.
Поправки внесены в план тем же днём.

## 1. Runtime-каталог и выход из ssh

**Догадка была неверной.** systemd удаляет `/run/user/UID`
(`user-runtime-dir@.service`, `user@.service(5)`), когда у пользователя
не остаётся сессий, и ещё через `UserStopDelaySec` (10 с). Но демон после
`setsid` остаётся в cgroup своей ssh-сессии: `setsid` меняет сессию и
группу процессов, не cgroup (`systemd-run(1)`, пример 5). При
`KillUserProcesses=no` scope такой сессии «брошен», и сессия живёт в
состоянии «closing», пока в нём есть процессы
(`src/login/logind-session.c:965-998`, `session_may_gc` :1327-1366) — то
есть `/run/user` живёт, пока жив демон. Это вывод из кода, на сервере не
проверено.

`KillUserProcesses=no` — умолчание дистрибутивов, хотя upstream говорит
«yes»: Debian и Ubuntu (`debian/rules`), Fedora и RHEL (`systemd.spec`),
Arch (PKGBUILD), NixOS (`logind.nix`). Предложение Fedora включить его не
принято. История: systemd 230 включил «yes» и сломал tmux и screen
(LWN 690151) — дистрибутивы ответили флагом сборки. При «yes» демон умрёт
при выходе; `systemd-run --user` без linger не спасает — user manager
останавливается вместе с последней сессией. Подсказку для этого случая
владелец отклонил.

**Настоящая проблема — другая.** Разные ssh-команды и rc-файлы видят
`XDG_RUNTIME_DIR` по-разному: в одной задан, в другой нет или
переопределён. Тогда два каталога — два замка — два демона. VS Code
вычищает `XDG_RUNTIME_DIR` из окружения оболочки ровно из-за этого
(`vscode/src/vs/platform/shell/node/shellEnv.ts:209-212`, issue #22593).
Сокеты вне `/run/user` держат все: tmux — `/tmp/tmux-UID`, orca —
`~/.orca-remote/`, herdr — `~/.config/herdr/` (даже при заданном
`XDG_RUNTIME_DIR`, тест `herdr/src/api/server.rs:1010-1022`), Zed —
`~/.local/share/zed/server_state/<id>/`.

`$HOME` для сокета и замка плох: на NFS flock ненадёжен (поэтому у
Remote-SSH есть `lockfilesInTmp`), на AFS/Kerberos дом пропадает после
выхода. `/tmp` чистит `systemd-tmpfiles` (`q /tmp 1777 root root 10d`),
но пропускает объект под BSD-flock «вместе со всем, что под ним»
(`tmpfiles.d(5)`) — а наш flock сейчас на файле `daemon.lock`, не на
каталоге.

**Вывод:** на сервере — всегда `/tmp/molf-$UID`, 0700, владелец
проверяется, не симлинк, flock на самом каталоге, длина пути сокета
≤ 103 байт (herdr проверяет так же, `src/platform/unix_common.rs:32-60`).

## 2. Окружение login-оболочки

Все, кто запускает сервер через `ssh host cmd`, берут окружение у
login-оболочки пользователя, и все наступали на одни грабли:

| кто | как | от чего защищается |
|---|---|---|
| Zed | `$SHELL -l -i -c '<server> --printenv >&0'`, JSON в fd 0 (`crates/util/src/shell_env.rs:75-170`) | баннеры rc в stdout; fish (`emit fish_prompt`), csh (argv0 `-`), nushell; `setsid`, чтобы интерактивная оболочка не взяла терминал; SHLVL выброшен |
| VS Code | `$SHELL -i -l -c` и `process.env` между случайными маркерами (`shellEnv.ts:115-160`) | таймаут 10 с; `VSCODE_RESOLVING_ENVIRONMENT=1`, чтобы rc пропустил тяжёлое; `XDG_RUNTIME_DIR` выброшен |
| zeron | `-l -i -c`, при неудаче `-l -c`; маркеры BEGIN/END, `TERM=dumb` (`crates/harness/src/shell_env.rs`) | жёсткий таймаут, чтение до маркера — внуки, держащие трубу, не вешают |
| orca | `$SHELL -lc` с таймаутом 8 с | «interactive configs (conda prompts) can hang» |

`SSH_AUTH_SOCK` не обрабатывает ни один: демон наследует агента первого
подключения, и после его разрыва путь мёртв. tmux обновляет его при
каждом подключении (`update-environment`).

**Вывод:** `proxy` перед запуском демона берёт окружение через `$SHELL
-l -i -c 'molf-server print-env'` с выводом в отдельный fd, `setsid`,
`TERM=dumb`, `MOLF_RESOLVING_ENVIRONMENT=1`, таймаут 10 с и повтор с `-l
-c`; ненулевой код терпится, если вывод разобрался. Выбрасываются
`SHLVL`, `XDG_RUNTIME_DIR`, `SSH_*`. `SSH_AUTH_SOCK` — новым сессиям от
последнего подключения, как в tmux.

## 3. Статический `molf-server` под musl

Пробная сборка в отдельном worktree, репозиторий не менялся.

- `libghostty-vt` собирается zig 0.16 из dev shell с `-Dtarget=x86_64-linux-musl
  -Dcpu=baseline` (≈ 57 с) и с `aarch64-linux-musl` (≈ 51 с): `.a` около
  18 МБ, нужна только libc, libc++ не нужна.
- Дерево `molf-daemon` под musl — без cpal, GPUI и openssl; C-код есть
  только у `ring`. Цели ставятся `rustup target add`.
- Штатный `build.rs` собирает libghostty-vt под хост, и линковка падает
  (`undefined reference to mmap64`, `arc4random_buf`, `preadv64`). С
  `GHOSTTY_VT_LIB_DIR` на musl-сборку — собирается.
- Тесты `molf-daemon` под `x86_64-unknown-linux-musl` — зелёные.
- aarch64: `CC`/`AR` — обёртки над `zig cc`/`zig ar`, выбрасывающие
  `--target=` (cc-rs передаёт `--target=aarch64-unknown-linux-musl`, zig
  его не понимает), линкер `rust-lld`.
- Результат: static-pie, `ldd` — «statically linked»; 58 МБ с отладкой,
  **8,5 МБ** (x86_64) и **7,4 МБ** (aarch64) после strip. `env -i
  ./molf-server --help` работает, демон стартует, создаёт сокеты и
  уходит по автовыходу; aarch64 — то же под `qemu-aarch64`.

Попутно: сейчас zig зовётся без `-Dcpu`, значит обычная сборка — под
родной процессор машины разработчика. Nix-пакет ставит `baseline` сам
(`ghostty/nix/libghostty-vt.nix:80`); `build.rs` должен тоже, иначе файл
на старом CPU сервера упадёт с SIGILL.

Что нужно в сборке: `build.rs` переводит rust-триплет в zig-триплет и
передаёт `-Dtarget` и `-Dcpu=baseline`; musl-цели в
`rust-toolchain.toml`; обёртки `CC`/`AR` и `rust-lld` для aarch64 (или
`cargo-zigbuild` — не пробовали); flake — musl-цель для
`libghostty-vt.nix` или `pkgsCross` — не проверено. Не замерено: насос
экранов на аллокаторе musl против glibc.

## 4. Несколько окон на одной сессии

**Размер.** tmux по умолчанию — `window-size latest`: размер клиента с
последним вводом, для каждого окна свой (`tmux.1:6340-6363`,
`server-client.c:1263-1279`); фокус не считается. herdr — так же
(«foreground client», `src/server/clients.rs:249-262`). zellij — минимум
по всем. orca закрепляет размер за одним «driver» и выбрасывает чужие
Resize — иначе «alt-screen grid garbles» (`resize-visibility.ts:47`). У
нас — MB3, тот же `latest`.

Где `latest` вредит: агентские TUI рисуют не в alt-screen и на SIGWINCH
стирают кадр по старой ширине — каждая смена ширины оставляет копию кадра
в прокрутке (huggingface/agent-manager PR #2, #3: лечили задержкой
Resize до устоявшегося размера и тем, что размер переходит только явным
действием). Claude Code под tmux `latest` получил окно 145×1 и залип,
перерисовывая одну строку (claudeissues #82795).

**OSC 52.** tmux и zellij пишут всем клиентам, что видят панель; herdr —
только foreground-клиенту, с комментарием «clipboard writes are
client-local side effects» (`server/headless.rs:2326-2331`). Для машин в
разных местах верен herdr: иначе копия попадёт в буфер чужой машины.

**Звонок и «просмотрено».** tmux шлёт звонок всем клиентам, herdr —
только активному. «Просмотрено» глобально у всех: zeron (LWW-метка,
`ARCHITECTURE.md:109`), orca, herdr, tmux.

**Один экземпляр окна на машине** — для справки, если понадобится: Zed на
Linux — датаграммный сокет с гонкой «проверил — удалил — занял»
(`crates/zed/src/zed/open_listener.rs:409-431`); VS Code — `listen`, при
`EADDRINUSE` подключиться, при `ECONNREFUSED` удалить и повторить, 10 с
на ответ (`src/vs/code/electron-main/main.ts:352-428`). У нас A4 держит
демон, и для окон через `proxy` это не нужно трогать (план, шаг 3).

**Выводы для molf:** размер — `latest` по MB3, но фокус не делает окно
«последним»; ушло последнее окно — размер остаётся, а не прыгает к
следующему; нижний порог строк и колонок; окно шлёт `Resize`, когда
размер устоялся, и не повторяет тот же. OSC 52 — окну, последним
печатавшему в эту сессию. Звонок — каждому окну, как сейчас.
«Просмотрено» — глобально, как сейчас.

## Что из этого взято

| что | откуда | куда |
|---|---|---|
| `/tmp/molf-$UID`, flock на каталоге, проверка длины | tmux, herdr, `tmpfiles.d(5)` | план, допущения |
| окружение login-оболочки через отдельный fd, таймаут, повтор | Zed, VS Code, zeron | план, допущения |
| `-Dtarget`, `-Dcpu=baseline` в `build.rs`, обёртки zig для aarch64 | пробная сборка | план, шаги 1–2 |
| `latest` с поправками, OSC 52 последнему печатавшему | tmux, herdr, agent-manager | план, шаг 3 |
