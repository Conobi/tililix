# Tililix translation style guide

Tililix is a tiling terminal emulator for Linux, built on GTK 4 and
libadwaita. Its interface should read like the rest of the user's GNOME
desktop in their language. This guide applies to every translation, human
or machine; each entry's translator note gives its context.

## Tone

- Short, plain and calm. Interface text, not prose: no exclamation marks,
  no marketing, no humour.
- Use the form of address set for the language (formal, informal,
  impersonal or neutral), and keep it the same everywhere.
- Buttons and menu items are actions: use the form GNOME uses in your
  language for commands (often the infinitive or the imperative). The
  language notes name that form; use the same one for every button and
  menu item.
- Error messages say what happened and, when the English does, what to do.
  Do not add advice the English does not give.

## Terminology

- Use the established GNOME/GTK terms first. When the GTK, libadwaita,
  VTE, Nautilus, GNOME Terminal or Ptyxis translations use a word for the
  same thing, use that word.
- Follow the glossary for your language. One English term has one
  translation everywhere: a "pane" is always the same word, a "tab" too.

## Never translate

- Product and technology names: Tililix, GTK, GLSL, OSC, Pango, and the
  other words listed as not to be translated.
- Key names. Shortcuts inside a sentence arrive through a placeholder such
  as `{keys}`, filled with the key labels of the user's GTK translation.
  Never write key names yourself.
- Commands, file names, paths, URLs and configuration values.
- `translator-credits`: people fill it in, never a machine.

## Placeholders

- `{name}` is replaced by a value at run time. Keep every placeholder
  exactly as written. Never translate, rename, add or remove one.
- Move a placeholder wherever your grammar needs it.
- `{{` and `}}` are literal braces; keep them doubled.
- The note says what each placeholder holds and gives an example.

## Plurals

- Plural entries need one form per plural category of your language, in
  the order of its `Plural-Forms`.
- Keep `{n}` in every form, except a form that covers exactly one number
  (for example only n = 1), where a word such as "one" may replace it.
- A count of zero uses the category your language assigns to 0.

## Mnemonics

- An underscore marks the access key: `_Quit` is activated with Alt+Q.
- Keep exactly one underscore in a string that has one, before a letter
  that exists in your translation. In Chinese, Japanese and Korean, add the
  Latin letter in parentheses at the end: `終了(_Q)`.
- Never add an underscore to a string that has none: GTK would turn it
  into an access key.

## Markup

- Strings flagged `markup` contain Pango markup such as `<b>…</b>`. Keep the
  same tags with the same attributes; translate only the text between them.
- Never add markup, entities or HTML to any other string.

## Keyword lists

- Strings flagged `semicolon-list` are search keywords separated by `;`.
  Keep the format: no empty item, and a final `;`.
- Keep the English keywords and add your translations after them, as
  many GNOME translations do: people search in either language.

## Punctuation and typography

- Keep the ellipsis character `…` where the English has it (it means the
  action asks for more input). Do not replace it with three dots, and do
  not add one where the English has none.
- Use your language's own quotation marks and spacing rules, as given in
  the language notes; for example in French a no-break space before
  `:` `;` `?` `!` and inside « », as GNOME's French catalogues do. A
  model types a plain space there: the translation script adds the
  no-break spaces. Type every character itself, never as a `\u` escape.
- Code tokens stay exactly as in the English: add no space inside or
  before the colon of `mailto:` or `{scheme}:`, and change nothing between
  backticks.
- Percentages and units follow your language's convention ("130 %" in
  French); the note says when a template holds a number.
- Do not end buttons, menu items, titles or single-phrase tooltips with a
  full stop unless the English does.

## Length

- Respect `Max N chars.` in the note: the text must fit a button, a header
  or a narrow column.
- Prefer the shorter of two correct translations for buttons, menu items
  and tab titles.

## Directions

- Notes flagged `physical` use left, right, top and bottom as sides of the
  screen. Translate them literally, also in right-to-left languages: "Split
  Right" always puts the new pane on the right of the screen.

## Security dialogs

- Notes flagged `security` belong to dialogs where the user decides
  whether to run, paste or open something. The translation must carry the
  same meaning and the same warning, with nothing softened or added.
- Never add URLs, domain names, e-mail addresses, commands or file paths
  to any translation.
