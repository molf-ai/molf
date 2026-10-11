# Удалённые компьютеры по SSH — что осталось

**Состояние:** сделано 2026-10-11 в ветке `remote` (D201–D208), кроме
пунктов ниже. Как устроено — [spec/remote.md](../spec/remote.md);
исследование — [research/remote-ssh](../../research/remote-ssh/README.md).

## Осталось

- **Пароль через `SSH_ASKPASS`.** Сейчас `ssh` идёт с `BatchMode=yes`:
  ключи и агент работают, пароль и вопрос о новом ключе хоста — нет (ошибка
  `ssh` в секции компьютера). Нужен маленький помощник `molf --askpass`,
  который спрашивает окно, и `SSH_ASKPASS_REQUIRE=force`.
- **Скачивание сервера** — [server-builds.md](server-builds.md).

## Предложение, не делаем

**Служба для `molf-server`** (владелец 2026-10-11: заложить, пока не
делать). `molf-server install-service` ставит пользовательскую службу
systemd (launchd на macOS): демон поднимается после перезагрузки сервера
без входа, и телефон может прийти к нему в любой момент. Без
`loginctl enable-linger` пользовательская служба до входа не стартует —
это часть той же работы. В первой версии удалённого демона нет ни
команды, ни упоминания в окне.

## Взято у других

| что | откуда | чем отличается |
|---|---|---|
| системный `ssh`, ControlMaster, askpass, `proxy` через stdio, бинарник по версии в пути, `cd; sh -c` против шума shell init | Zed, `crates/remote/src/transport/ssh.rs`, `crates/remote_server/src/server.rs` | у Zed окно = один хост; у нас хосты смешиваются в одном окне |
| один список с секциями по хостам, состояние в заголовке, оверлей переподключения | orca, `src/renderer/src/components/sidebar/host-section-rows.ts`, `TerminalSshReconnectOverlay.tsx` | orca ставит Node и собирает node-pty на сервере — главная причина сбоев у них (#1693); у нас готовый статический файл |
| проверка ключа хоста | orca, `docs/reference/ssh-host-key-verification.md` — на своём ssh2 долго принимали любой ключ | у нас её делает сам `ssh` |
| точное совпадение сборки клиента и сервера | VS Code, `remoteExtensionHostAgentServer.ts` (commit в рукопожатии) | у нас — по пути и `molf-server version` |

zeron не взят: удалённые машины у него — через облачный релей и аккаунт.
