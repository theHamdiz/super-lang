# Super on GitHub

GitHub colors files and fills the language bar with [Linguist](https://github.com/github-linguist/linguist). It shows a language by name only when Linguist knows it, and Linguist does not know Super yet. `.sr` files are therefore plain text on GitHub and do not appear in the bar. No setting of a repository can change that; `.gitattributes` can only choose among the languages that Linguist has. Ours says `Super` already, leaves out what is not part of the language (the comparison programs of the benchmarks, the website, generated files), and needs no change later.

## When Linguist accepts a language

Its [rules](https://github.com/github-linguist/linguist/blob/main/CONTRIBUTING.md) ask for use in the wild: GitHub's code search has to find about 2,000 `.sr` files indexed within the last year, forks left out, spread over many owners. Requests for new languages without that are closed. This [search](https://github.com/search?type=code&q=NOT+is%3Afork+path%3A*.sr) shows the current number. No other language in Linguist uses `.sr`.

## The request

1. Fork Linguist and put [`languages.yml`](languages.yml) of this folder into `lib/linguist/languages.yml`, in alphabetical order.
2. `script/add-grammar https://github.com/theHamdiz/super-lang` takes the TextMate grammar with the scope `source.sr` from this repository, which has the MIT license.
3. Copy a few real programs to `samples/Super/`, for example `examples/00_hello_api/src/main.sr` and `stdlib/core/list.sr`, and name their license (MIT).
4. `script/update-ids`, then `bundle exec rake test` and `bundle exec script/cross-validation --test`.
5. Open the pull request with the link to the search above.
