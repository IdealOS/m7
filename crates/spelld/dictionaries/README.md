# Dictionaries that come with spelld

Hunspell dictionaries, built into the program. Each has its own licence, beside it, which
isn't the project's.

| folder | what | licence |
| --- | --- | --- |
| `en-US` | American English, `en_US` 2020.12.07 from [SCOWL](http://wordlist.aspell.net/), unchanged, by way of [wooorm/dictionaries](https://github.com/wooorm/dictionaries) | [Permissive](en-US/LICENSE) (SCOWL's and Ispell's BSD terms): it may be copied, changed and sold with its notices, which the `licence` method gives |

Before adding one, read its licence. The project is Apache-2.0, so a dictionary under the
GPL alone can't be built in. The one inside the `spellbook` crate's own package is GPL-2.0:
don't copy that. (The crate itself is MPL-2.0, which `deny.toml` allows.)
