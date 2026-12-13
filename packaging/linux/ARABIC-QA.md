# Arabic localization QA

The Arabic locale is expected to contain the same 855 translation keys as
`locales/en.json`. The test suite checks complete key coverage, non-empty
values, and placeholder parity.

The UI font audit includes Arabic text and uses the bundled Noto Sans Arabic
font. A shaping test checks that joined Arabic letters are shaped together.
Arabic is registered as an RTL language so the interface mirrors its layout.

The Linux package remains separate from the official FMX installation:
`fmx-arabic` binary identity, desktop launcher, tools directory, user data,
configuration and cache all use Arabic-specific paths.
