# Сторожа: что осталось

**Состояние:** решено владельцем 2026-10-22 (D306, D307, D308); к релизу,
шаг 5 ([release.md](release.md)). Сделано на Linux 2026-10-22 и
перенесено в спеку: [daemon.md](../spec/daemon.md) DM13–DM20, PR7;
[architecture.md](../spec/architecture.md) A2; [terminal.md](../spec/terminal.md)
T12; [remote.md](../spec/remote.md) RM5, RM11a; [tray.md](../spec/tray.md)
TR2, TR4; [settings.md](../spec/settings.md) C16; уточнения плана — D309.
Здесь — то, чего ещё нет. Перезагрузка машины, вывод на диске и
продолжение агентов — [restore.md](restore.md), [agent-resume.md](agent-resume.md).

## Шаг 6. Windows

Сейчас на Windows ConPTY держит рабочий, сессии с ним и уходят, а запись
замка сторожа не называет ([windows.md](../spec/windows.md), «Расхождение»
после WIN5). Нужно:

- Сторож на ConPTY в `molf-hold` (`windows-sys`): псевдоконсоль, каналы,
  задание сессии без kill-on-close, запуск программы — перенос из
  `molf-session/src/pty/windows.rs` (`spawn_guard`, окружение из реестра
  D266, `STARTF_USESTDHANDLES`, `ConptyReleasePseudoConsole`, 5 с на
  `ClosePseudoConsole`). Опыт на стенде 2026-10-22: убитый создатель
  ConPTY — `cmd` и OpenConsole живут, ввод, вывод и код выхода работают.
- Канал к демону — `\\.\pipe\molf-<sid>-hold-<id>-<pid>` с DACL «только этот
  пользователь»; ввод и размер — кадрами `INPUT` и `RESIZE` (теги уже
  есть в `wire.rs`): дескриптор консоли не передать, `ResizePseudoConsole`
  работает только у владельца (допущение: ввод через сторожа, а не
  дубликатом канала — один путь).
- Сторож — с `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP |
  CREATE_BREAKAWAY_FROM_JOB` (WIN5); у exe описание «molf session».
- Заблокированный exe: `molf-hold.exe`, `conpty.dll`, `OpenConsole.exe` —
  копии в `%LOCALAPPDATA%\molf\hold\<хеш содержимого>\`, сторожа оттуда,
  папки без живых сторожей удаляются при старте; окно запускает мастер
  тоже из копии.
- Передний план (WIN12) — по дереву от pid программы из `HELLO`.
- Запись замка с полем сторожа (`lifecycle::record`) — когда всё выше
  есть: до того окно другой сборки спрашивает, а не меняет молча.
- `molf-hold.exe` в zip `windows-package`.

Тесты: `molf-session/tests/windows.rs` через сторожа; «убит демон —
программа жива, ввод и размер работают, демон поднят»; живые
`windows::*`. Проверка: стенд, `cargo xtask windows`.

## Проверки, которых не было

- macOS (`ssh laptop`, владелец не нужен): `cargo test --workspace
  --exclude live` (в том числе `molf-hold`, `tests/master.rs`,
  `tests/holders.rs`); живой `macos::restore` — переписан под сторожей,
  не запускался; `nix build` и `molf-hold` в `molf.app/Contents/MacOS`.
- Живой слой на Linux под headless sway, не только Xvfb: `restore`,
  `stop_all_with_idle_shells_asks_nothing`,
  `other_build_with_holders_is_replaced_and_the_sessions_stay`.
- `vim` с длинной историей и агент посреди хода через замену сборкой —
  сравнение экранов, «уведомление не повторилось» вживую.

## Допущения, которые ещё проверить

1. **Выход из системы на Linux.** При `KillUserProcesses=no` (умолчание
   systemd) сторожа переживают logout, и после входа оболочки сессий
   держат старые `WAYLAND_DISPLAY` и адрес D-Bus. Проверить у владельца
   (`loginctl show-user`); обновлять окружение стола у живых оболочек —
   отдельно, потом.
2. **Удалённый molf на macOS.** Упавший рабочий удалённой сборки мастер
   поднимает из своего exe; на Linux это работает и для удалённого файла
   (`/proc/self/exe`), на macOS нет: мастер пишет в лог и уходит, сессии
   ждут окна.
3. **Разрешения macOS у подхваченных сессий.** У iTerm2 сессии под
   подхваченным сервером теряли разрешения TCC (issue 12106). Проверить
   микрофон и Local Network в подхваченной сессии на ноутбуке.
4. **Запросы терминала без демона остаются без ответа.** Программа,
   спросившая цвет фона или курсор в эти секунды, ждёт или берёт своё
   умолчание. Отвечать из сторожа — значит разбирать VT в нём.
5. **Откат на сборку без сторожей закрывает сессии без вопроса**: её окно
   считает детей демона, сторожа его детьми не являются — счёт 0. До
   релиза терпим.
