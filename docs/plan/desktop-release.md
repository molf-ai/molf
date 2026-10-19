# Сборки для Windows, macOS и Linux с установщиками

**Состояние:** решено владельцем 2026-10-20 — к релизу. Не начат. Какие
форматы — допущения ниже, ждут владельца.

## Зачем

Сейчас molf ставит только владелец: Nix на Linux и Mac, zip для Windows
из `cargo xtask windows-package` (A10c). Чужому человеку нужен один файл
со своей платформы, который ставится привычно.

## Как это выглядит

Один CI (вместе с [server-builds.md](server-builds.md)) на тег собирает:

| платформа | формат (допущение) | подпись |
|---|---|---|
| macOS | `molf.app` в `.dmg`, универсальный (arm64 + x86_64) | Developer ID + нотаризация — иначе Gatekeeper |
| Windows | установщик `.msi` (WiX) или `.exe` (Inno/NSIS) в `%LOCALAPPDATA%`, без прав администратора; zip остаётся | Authenticode; без неё SmartScreen и Smart App Control (D269) |
| Linux | `tar.gz` + скрипт установки в `~/.local`, как у Zed; `.deb` и `.rpm` | подпись пакетов — по желанию |

Не годятся (из server-builds.md): AppImage — демон переживает окно и
потерял бы бинарник; Flatpak — песочница мешает запускать шеллы и агентов.

## Открыто — вопросы владельцу

- Сертификаты: Apple Developer, сертификат Windows (EV или Azure Trusted
  Signing).
- Обновление: свой апдейтер (как у Zed), Sparkle на Mac и winget/MSIX на
  Windows, или только «вышла новая версия» со ссылкой. Обновление окна
  при живом демоне упирается в D209/D286 и [live-upgrade.md](live-upgrade.md).
- Каналы: Homebrew cask, winget, AUR, nixpkgs — какие к релизу.
- Где публиковать — GitHub Releases `molf-ai/molf` (то же открыто в
  server-builds.md).

## Проверка

Чистая машина каждой платформы (VM или стенд): скачал → поставил → `molf`
с ярлыка и из терминала → агент в сессии → удаление не оставляет
мусора, кроме настроек.
