# E71 `full_return` — leaving an agent viewed full

Leaving an agent viewed full (Esc): the full agent goes, the view's background draws, THEN the
cells show — never a cell over a missing or old background.

It runs as a case of E87's group (#925): `case.rs`, called by `../E87_skins/probe.rs`.
