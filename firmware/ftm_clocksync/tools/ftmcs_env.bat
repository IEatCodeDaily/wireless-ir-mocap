@echo off
set MSYSTEM=
set "IDF_PATH=C:\tmp\esp-idf-5.5.1"
set "IDF_TOOLS_PATH=C:\Users\raisa\.espressif"
set "IDF_PYTHON_ENV_PATH=C:\Users\raisa\.espressif\python_env\idf5.5_py3.12_env"
set "ESP_ROM_ELF_DIR=C:\Users\raisa\.espressif\tools\esp-rom-elfs\20241011"
set "PATH=C:\Users\raisa\.espressif\python_env\idf5.5_py3.12_env\Scripts;%PATH%"
set "PATH=C:\Users\raisa\.espressif\tools\idf-exe\1.0.3;%PATH%"
set "PATH=C:\Users\raisa\.espressif\tools\ninja\1.12.1;%PATH%"
set "PATH=C:\Users\raisa\.espressif\tools\cmake\3.30.2\bin;%PATH%"
set "PATH=C:\Users\raisa\.espressif\tools\ccache\4.10.2;%PATH%"
set "PATH=C:\Users\raisa\.espressif\tools\xtensa-esp-elf\esp-14.2.0_20260121\xtensa-esp-elf\bin;%PATH%"
set "PATH=C:\Users\raisa\.espressif\tools\riscv32-esp-elf\esp-14.2.0_20260121\riscv32-esp-elf\bin;%PATH%"
for /d %%D in (C:\Users\raisa\.espressif\tools\xtensa-esp-elf-gdb\*) do set "PATH=%%D\xtensa-esp-elf-gdb\bin;%PATH%"
set PYTHON=C:\Users\raisa\.espressif\python_env\idf5.5_py3.12_env\Scripts\python.exe
