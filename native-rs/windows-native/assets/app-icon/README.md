# Windows application icon

Artwork supplied by Saymon (mogq), who created it and asked for it to be
used as the Windows application icon. Source: the user-supplied 1024×1024
RGBA `icon.png`, SHA-256
`e820f749808f01d4923bc5a45d02c8f584b2cb3c7bb04b4133a88419fa8ac2f0`.

`make_ico.py icon.png re-teledrive.ico` uses Pillow only for this offline
conversion. It preserves the square aspect, alpha and original artwork
without added padding, recoloring or drawing. The ICO contains transparent
32-bit frames at 16/20/24/32/40/48/64/96/128/256 pixels; the build adds
their original PNG bytes to Win32 RT_ICON/RT_GROUP_ICON resources.
Internal UI glyphs and Android artwork are unchanged.
