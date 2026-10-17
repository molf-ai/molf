# Windows: демон и окно

**Состояние:** решено владельцем 2026-10-16 (D265, D269): molf на Windows
целиком — демон и окно нативно, всё, что есть на Linux и macOS; минимум —
Windows 11, x86_64; без подписи exe; демон в WSL — отдельный отложенный шаг
([windows-wsl.md](windows-wsl.md)). Ветка `windows`. **Сделано и проверено
на стенде 2026-10-17** и описано в спеке: стенд (TS11
[testing.md](../spec/testing.md), D272); демон в ConPTY, `molf.com`, окно со
своим демоном, агенты и хуки, клавиши ConPTY, трей, сеть, `ssh` и zip
поставки — [windows.md](../spec/windows.md) WIN1–WIN20, A10c, D274–D281.
Здесь — то, что из десяти срезов ещё не сделано или не проверено. Без
пометки «решено» — допущения.

## Что осталось по срезам

Срезы 1, 2, 3 и 10 сделаны целиком (поставка — без проверки на чужой
машине, она у владельца). Из остальных:

### 4. Агенты и уведомления

Toast с тегом сессии, замена и снятие — сделаны и проверены (WIN17, D280).

- **Звук.** GPUI на Windows зашит в «тихо»: `agent.sound` не исполняется.
  Патч на `gpui-pre-windows` в `vendor/patches/` (D271) — когда владелец
  захочет звук.
- **Клик по toast** доходит, пока процесс окна жив; после — нужен
  COM-активатор, не сейчас.
- **Подпись — вопрос владельцу** (D269 под сомнением). SmartScreen и
  Defender неподписанный zip пропускают одним «Run anyway»; Smart App
  Control во включённом состоянии блокирует файлы по приговору облака без
  обхода — на стенде так встал `molf.com`. Он включается сам на чистых
  установках Windows 11, которые сочтёт подходящими. Варианты: подписывать
  (Azure Trusted Signing — около $10 в месяц, или сертификат), MSIX через
  Store, или оставить и сказать в README, что при SAC molf не запустится.
- **Риск, найденный прогоном:** `--version` CLI ждут 3 с, и
  `VersionUnreadable` снимает шим. Под нагрузкой стенда свежий `.cmd`
  однажды не уложился — агенты остались без хуков до следующей установки.
  Холодный `claude.cmd` из npm — это запуск node: срок для Windows и
  поведение при «не успел» — вопрос владельцу.

### 5. Трей

Сделан и проверен (WIN18): иконка, её возврат после Explorer, меню. Не
проверено: точка внимания на иконке (TR5) — иконка в overflow.

### 6. Раскладка, окна, клавиатура, восстановление

Сделан и проверен: клавиши, AltGr и мёртвые клавиши, перетаскивание и
отрыв мышью (WIN16, D281).

### 7. Настройки и голос

Настройки проходят слой 1, окно настроек — слой 3 (`settings`: открыть,
выбрать, увидеть в файле, закрыть). Голос проверен до микрофона (WIN20, `windows-live layer3`):
WASAPI открывает вход звуковой карты VM и отдаёт сэмплы. Речь до
распознавания на Windows не проверена — в VM только нули, ключа на стенде
нет; это одна проба владельца на железе (`ctrl-q`, фраза, `ctrl-q`).

### 8. Телефон

Сделан и проверен по сети VM сквозь брандмауэр (WIN19, `windows-live
phone`); вопрос брандмауэра на столе, Private и Public, «Allow» и «Cancel» —
спайком вручную. Не проверено: тот же вопрос у пользователя без прав
администратора.

### 9. Другие хосты

Сделан и проверен (WIN19, `windows-live hosts`): по ключу и по ключу под
passphrase через `molf.exe` как askpass. Не проверено: два вопроса подряд на
связь и заливку сервера — без `ControlMaster` в Win32-OpenSSH (#405) их
задаст каждый `ssh`, а заливки на стенде нет (сервер там уже лежит).
Сервер для Linux-хоста окно положить не может (D212) — до
[server-builds.md](server-builds.md) вручную.

### Ещё не проверено нигде

Job, запрещающий выход (WIN5): запасные WMI и `ShellExecute` не сделаны,
пока такой job не встретился — у настоящих VS Code и Windows Terminal не
замерено; `exec` в Git Bash внутри сессии.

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
