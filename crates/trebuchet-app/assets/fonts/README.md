# Fonts

| File | Source | License |
|---|---|---|
| `Inter-Regular.ttf`, `Inter-SemiBold.ttf`, `Inter-Bold.ttf` | [Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1), `extras/ttf/` | SIL Open Font License 1.1, `Inter-LICENSE.txt` |
| `Phosphor-Icons.ttf`, `Phosphor-Icons-Fill.ttf` | [Phosphor Icons](https://phosphoricons.com) as shipped by `egui-phosphor` 0.14 (`res/Phosphor.ttf`, `res/Phosphor-Fill.ttf`), reduced to the icon code points | MIT, `Phosphor-LICENSE.txt` |

The console uses Hack, which egui ships (as the original Trebuchet did with `Hack-Regular.ttf`).

**Why the icon fonts are reduced:** Inter has its own glyphs in the private use area where Phosphor puts its icons,
and the full Phosphor font maps `a`–`z` to blank glyphs for its ligatures. With only the icon code points left,
the icon font can come first in every family: icons come from Phosphor, all text from Inter.

```sh
pip install fonttools
pyftsubset Phosphor.ttf      --unicodes="U+E000-F8FF" --layout-features='' --no-hinting --output-file=Phosphor-Icons.ttf
pyftsubset Phosphor-Fill.ttf --unicodes="U+E000-F8FF" --layout-features='' --no-hinting --output-file=Phosphor-Icons-Fill.ttf
```
