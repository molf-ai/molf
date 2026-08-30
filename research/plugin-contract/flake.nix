{
  # Окружение своё у каждого исследования, а не общее на research/.
  #
  # Причина не в аккуратности, а в воспроизводимости замеров: `flake.lock`
  # пинит nixpkgs, и общий лок означал бы, что обновление ради нового
  # исследования молча меняет окружение всех прежних — включая закрытые, чьи
  # числа снимались под старым пином. Заодно исследование остаётся выбрасываемым
  # целиком: удалили папку — не осталось ничьих зависимостей этажом выше.
  #
  # Цена — десяток строк системных библиотек GPUI продублируется в следующем
  # исследовании, которому они понадобятся. Это дешевле общего `lib/*.nix`,
  # который снова связал бы исследования между собой, только неявно.
  description = "molf · research/plugin-contract — окружение спайка (GPUI, два wasm-рантайма)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };

        # Что нужно, чтобы собрать GPUI на Linux. Список снят с flake.nix
        # gpui-component (references/gpui-component/flake.nix) и урезан:
        # gtk3/atk/gio нужны там ради webview, у нас его нет.
        gpuiLibs = with pkgs; [
          wayland
          libxkbcommon
          libxcb
          libx11
          libxcursor
          vulkan-loader
          vulkan-headers
          fontconfig
          freetype
          openssl
        ];

        buildTools = with pkgs; [
          pkg-config
          cmake
          gcc
          # Rust НЕ пиним: на машине rustup, версия живёт в rust-toolchain.toml.
          # Пин тулчейна через nix добавил бы rust-overlay во входы и вторую
          # копию тулчейна — цена без выгоды, пока эксперименты локальные.

          # Два рантайма разом: спайк меряет их супервизию друг против друга.
          wasm-tools
          wasmtime

        ];
      in
      {
        devShells.default = pkgs.mkShell {
          packages = buildTools ++ gpuiLibs;

          env = {
            RUST_BACKTRACE = "1";
            # GPUI грузит vulkan/wayland через dlopen — pkg-config их не найдёт.
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibs;
          };

          shellHook = ''
            # rustup ставит тулчейн в ~/.cargo/bin; nix develop его не подхватит.
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "plugin-contract: $(rustc --version 2>/dev/null || echo 'rustc не найден — поставь rustup')"
          '';
        };
      });
}
