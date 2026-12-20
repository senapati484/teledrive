# Original TeleDrive typefaces in the native Windows build

The [pinned application HTML](https://github.com/senapati484/teledrive/blob/4b381a309d4921ea194fd48a2f25a483f0f2984c/index.html#L7-L9) references Google Fonts, not fonts checked into TeleDrive. The [original stylesheet](https://github.com/senapati484/teledrive/blob/4b381a309d4921ea194fd48a2f25a483f0f2984c/src/index.css#L24-L25) puts Google Sans at the head of the normal UI/heading font stack, followed by Inter, platform sans-serif, then Roboto.

## Public, licensed source and native packaging

All three masters below are SHA-256 pinned from the official Google Fonts distribution, HEAD [ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9). They each ship with the SIL Open Font License 1.1, and the original license notices are present next to the collections and together in the portable package's FONT-NOTICES.txt.

| Family | Version read from its font | Browser URI version | Web recipe → native face |
| --- | --- | --- | --- |
| [Google Sans](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/googlesans) | 14.000, source build 08f2ac800 | Google Fonts v77 | wght 400/500/600/700, opsz 18, GRAD 0 |
| [Inter](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/inter) | 4.001, git 66647c0bb | Google Fonts v21 | wght 400/500/600/700, opsz 14 |
| [Roboto](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/roboto) | 3.015 (2026) | Google Fonts v51 | wght 400/500/700, wdth 100 |

A Windows Chrome request to TeleDrive's exact Google Fonts CSS URL returned normal WOFF2 subset faces, with only the weight axis live. Decoding the Latin and Cyrillic subsets showed the same versions listed above. Outlines and advance widths of the sampled glyphs matched the official masters at the declared weights and the fixed non-weight axes. Compiled TrueType static instances can round fractional interpolated design coordinates to font units; GDI rasterization is not Chromium rasterization.

The bundled collections keep the masters' complete Unicode coverage and shaping tables; in particular, Google Sans covers Cyrillic and Devanagari in addition to Latin. These are not Chinese/Japanese/Korean or emoji fonts; the browser needed platform fallback for those too. The native renderer delegates missing glyphs to Windows; private GDI font linking and native EDIT fallback can depend on the installed language/emoji support and are not proven equivalent to Chromium for CJK or emoji. System-owned dialog chrome/file pickers are not redistributed. Markdown and code previews use distinct platform/monospace styling upstream; no restricted platform font or a guessed replacement is copied.

## Rebuild from the exact sources

Using FontTools 4.61.1, save these official files to a scratch folder under the indicated names and run:

    python build_from_masters.py /path/to/official/masters /path/to/scratch-ttc
    python pack_collections.py /path/to/scratch-ttc /path/to/repository-assets/fonts

- google.ttf: [Google Sans master](https://github.com/google/fonts/blob/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/googlesans/GoogleSans%5BGRAD%2Copsz%2Cwght%5D.ttf), SHA-256 d0a87d835a944b8b40d0e82a5651bb59ab97b936a2aeed5946eb57e7b2a3a90a
- inter.ttf: [Inter master](https://github.com/google/fonts/blob/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/inter/Inter%5Bopsz%2Cwght%5D.ttf), SHA-256 29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031
- roboto.ttf: [Roboto master](https://github.com/google/fonts/blob/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/roboto/Roboto%5Bwdth%2Cwght%5D.ttf), SHA-256 d7598e12c5dbef095ff8272cfc55da0250bd07fbdecbac8a530b9b277872a134

Google Sans wght=600 is a real interpolation, not bold simulation. The source has no named 600 STAT record; the native generator supplies the corresponding conventional Google Sans SemiBold GDI name. Static regular, medium, and bold derive their original names from the official master. Each family is a TTC sharing identical tables across its weights. The binary embeds lossless zlib data for each TTC in parts of at most 96 KiB, checks the zlib trailer and the exact reconstructed size, and loads each original TTC image with AddFontMemResourceEx. Windows makes a private in-process copy; the bounded decompression buffer is dropped immediately afterwards. The package does not change system-installed fonts or registry entries and never downloads font assets at runtime.

The native Windows test selects every requested weight in a physical GDI memory DC at 96 and 144 DPI, checks the realized face name and original OS/2 + cmap tables, verifies non-missing script glyph indices, and paints/test-reads the same DIB without any screen capture.

## Exact shipped contents

Packed with zlib 1.4; checksums for each transport part are in SHA256SUMS.

| Family | TTC bytes | TTC SHA-256 | Zlib bytes | Zlib SHA-256 | Parts |
| --- | ---: | --- | ---: | --- | ---: |
| GoogleSans | 9158836 | bb8debe964055785d633aca4e583ec1e5dabfa8f9352e857e113c119d9aeda95 | 3155895 | e8e4668272aa3c7764d39a77804fdfc02bcd17129c5fbf76864dadbdde1f84b9 | 33 |
| Inter | 1214268 | 4aabefdb345d457e5c212b6a78436ca86064aa2621ea100dacd70c82d5faf7c8 | 578431 | 7adc958d746eda46ce34804d9d2868d1b0fb3ead793de872895ab8e3080e11a0 | 6 |
| Roboto | 447748 | c1e2b5c81a2a28f541e0d7d99d63ce6964884a6e72daa44a3f50841bd8e8d2e2 | 265729 | f22591c34ef31e41d4516040953c9ec0b65f3bd39ddd9934ff8a6f2bbd1c1832 | 3 |
