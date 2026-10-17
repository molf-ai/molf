@rem The stand's build environment, for ssh commands and desktop jobs alike:
@rem the toolchains, cargo's caches and the build output live on the cache
@rem disk M:, which outlives the disposable system disk of each run.
@set CARGO_HOME=M:\cargo
@set RUSTUP_HOME=M:\rustup
@set CARGO_TARGET_DIR=M:\target
@set CARGO_TERM_COLOR=never
@rem molf's own ConPTY (vendor/fetch-conpty.sh), for tests and builds run here.
@set MOLF_CONPTY=C:\molf\vendor\conpty
@set PATH=%USERPROFILE%\.cargo\bin;C:\tools\zig;C:\Program Files\Git\cmd;C:\Program Files\PowerShell\7;%PATH%
