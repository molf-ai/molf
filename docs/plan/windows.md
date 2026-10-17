# Windows: демон и окно

**Состояние:** решено владельцем 2026-10-16 (D265, D269): molf на Windows
целиком — демон и окно нативно, всё, что есть на Linux и macOS; минимум —
Windows 11, x86_64; без подписи exe; демон в WSL — отдельный отложенный шаг
([windows-wsl.md](windows-wsl.md)). Ветка `windows`. **Сделано и проверено
на стенде 2026-10-17** и описано в спеке: стенд (TS11
[testing.md](../spec/testing.md), D272); демон в ConPTY, `molf.com`, окно со
своим демоном, агенты и хуки, клавиши ConPTY, трей, сеть, `ssh` и zip
поставки — [windows.md](../spec/windows.md) WIN1–WIN19, A10c, D274–D279.
Здесь — то, что из десяти срезов ещё не сделано или не проверено. Без
пометки «решено» — допущения.

## Что осталось по срезам

Срезы 1, 2, 3 и 10 сделаны целиком (поставка — без проверки на чужой
машине, она у владельца). Из остальных:

### 4. Агенты и уведомления

- **Toast вживую.** Путь GPUI с `set_app_identity` и `IconUri` собран
  (WIN17), но показ, замена и снятие toast на стенде не проверены: слой 3
  читает UIA окна, а toast — окно оболочки. Способ — xa11y по процессу
  `ShellExperienceHost` или `explorer`; спайк.
- **Звук.** GPUI на Windows зашит в «тихо»: `agent.sound` не исполняется.
  Патч на `gpui-pre-windows` в `vendor/patches/` (D271) — когда владелец
  захочет звук.
- **Клик по toast** доходит, пока процесс окна жив; после — нужен
  COM-активатор, не сейчас.
- **Defender и SmartScreen** — спайк на чистом снимке без исключений:
  неподписанный `claude.exe` (копия шима), запускающий `claude.cmd`. Если
  бьёт — для Claude Code хуки без шима, через `--settings`; Codex без шима
  не обходится.
- **Риск, найденный прогоном:** `--version` CLI ждут 3 с, и
  `VersionUnreadable` снимает шим. Под нагрузкой стенда (Defender после
  большой сборки) свежий `.cmd` однажды не уложился — агенты остались без
  хуков до следующей установки. Холодный `claude.cmd` из npm — это запуск
  node: срок для Windows и поведение при «не успел» — вопрос владельцу.

### 5. Трей

Помощник, иконка и уход вслед за демоном проверены слоем 3 (WIN18). Не
проверено: меню (Open window, Stop daemon) — через UIA области
уведомлений; иконка после перезапуска Explorer; точка внимания.

### 6. Раскладка, окна, клавиатура, восстановление

Слой клавиш Windows и `ctrl-v` — в спеке (WIN16). Не проверено в слое 3:
приёмки [windowing.md](../spec/windowing.md) и
[terminal.md](../spec/terminal.md) — вкладки, сплиты, перетаскивание,
отрыв окна и возврат, буфер обмена. AltGr приходит как ctrl+alt, мёртвые
клавиши — разбор, как D133 на macOS; `key_char` у GPUI на Windows с
AltGr — спайк.

### 7. Настройки и голос

Настройки собраны и проходят слой 1; окно настроек в слое 3 не
проверено. Голос: микрофон — `cpal` на WASAPI (собирается), в VM звука нет;
источник звука для стенда (вход QEMU из файла или виртуальное устройство)
— спайк.

### 8. Телефон

Ядро телефона против демона на Windows по TLS на loopback — слой 1 (WIN19).
Не проверено: `mobile-live` против демона в VM (проброс порта
`hostfwd`), диалог брандмауэра и сеть Public вживую.

### 9. Другие хосты

`ssh` с подменой — слой 1 (WIN19). Не проверено: настоящий Win32-OpenSSH —
окно в VM ходит по `ssh` к демону на машине владельца (приёмка
[remote.md](../spec/remote.md) в слое 3); askpass через `molf.exe`; два
вопроса пароля на связь и заливку. Сервер для Linux-хоста окно положить не
может (D212) — до [server-builds.md](server-builds.md) вручную.

### Ещё не проверено нигде

Запуск демона из VS Code и Windows Terminal — выходит ли он из их job
(WIN5; запасные WMI и `ShellExecute` не сделаны, пока такой job не
встретился); PowerShell 5.1 (на стенде по умолчанию 7); `molf` в Git Bash
(ищет `.exe`, WIN2); `exec` в Git Bash внутри сессии.

## После порта

Решено владельцем 2026-10-16 (D269): `cargo xtask windows-live` запускается
вручную — когда трогаем Windows или по запросу, а не на каждую правку:
прогон долгий. Цена — Windows может тихо сломаться от правки общего кода
между прогонами; это принято.

## Не входит

Демон в WSL — [windows-wsl.md](windows-wsl.md). Windows как удалённый хост
по `ssh` (`molf-server proxy` за sshd с cmd или PowerShell) — потом.
Служба, переживающая logoff, — вместе с
[server-service.md](server-service.md). Windows 10 и ARM64 — нет.

## Где смотреть

| что | где |
|---|---|
| libghostty-vt на Windows | herdr `build.rs` (цель Zig для msvc, `static=ghostty-vt-static`), `vendor/libghostty-vt.patches.md`; Windows у них в превью, архив — `herdr.exe` со своим ConPTY |
| ConPTY в Rust | `references/alacritty/alacritty_terminal/src/tty/windows/conpty.rs`, `references/herdr/vendor/portable-pty/src/win/psuedocon.rs` (свой dll, sha256, `HERDR_WINDOWS_CONPTY=system`) |
| Тесты ConPTY | microsoft/terminal `src/winconpty/ft_pty/ConPtyTests.cpp`, `src/host/ut_host/VtIoTests.cpp` |
| Процессы и cwd | herdr `src/platform/windows.rs` (`process_cwd`, цепочки npm и Git Bash), WezTerm `mux/src/localpane.rs` и `procinfo` |
| AF_UNIX на Windows | WezTerm `wezterm-mux-server-impl/src/local.rs`, Zed `references/zed/crates/net/src/` (`smol::Async`) |
| Демон вне job | Zed `crates/remote_server/src/windows.rs` (`ShellExecute`), herdr (WMI) |
| Окружение из реестра | microsoft/terminal `src/inc/til/env.h` |
| Шим без `exec` | uv-trampoline `bounce.rs`, Scoop `rust/shim.rs`, mise `windows_shim_mode` |
| Интеграция PowerShell | VS Code `terminalEnvironment.ts`, `shellIntegration.ps1`; orca `windows-powershell-hook-launcher.ts` |
| Хуки Codex на Windows | openai/codex `codex-rs/hooks/src/engine/command_runner.rs` |
| Трей | tauri-apps/tray-icon `src/platform_impl/windows/mod.rs` |
| Уведомления | `gpui-pre-windows` `system_notifications.rs` |
| ssh на Windows | Zed `remote/src/transport/ssh.rs`; Win32-OpenSSH #405, #1726, #2115 |
| Мост в сессию стола | Qt minicoin `minicoin/util/run_helper.ps1` |
| Образ VM | M-Labs wfvm (`autounattend.nix`, `utils.nix`), rgl/windows-vagrant (`windows-evaluation-isos.json`) |
| UIA на CI | xa11y `scripts/run_integ_tests_windows.ps1`, `.github/workflows/ci.yml` |
| WARP в тестах | storytold/photocraft `crates/testkit/src/gpu.rs`, `.config/nextest.toml` (не больше четырёх WARP-устройств параллельно) |

## Из архива

Ничего, кроме зоны модификаторов (D6, K8: Windows — на Linux-слое,
`ctrl-shift-*`): в архиве Windows не планировался.
