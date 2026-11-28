# Translations

snapy's interface is written in Russian and English right in the code
(`t("Сохранить", "Save")`). Any other language is a file here:
`lang/<code>.toml`, where `<code>` is the language code Windows uses
(`de`, `fr`, `pt`, `uk`…). Every file in this folder is built into the exe;
with the language set to «As Windows» a Windows in that language picks it.

1. Make the template with every interface text:
   `cargo test --release writes_the_translation_template -- --ignored`
2. Copy `lang/template.toml` to `lang/<code>.toml`, set `meta.name` to the
   language's own name (`Deutsch`), and translate the values:
   `"Save" = "Speichern"`. An empty value shows the English text.
3. Keep every `{…}` of the English text in the translation, in any order
   except plain `{}`, which fill in order: `"Capture {n}" = "Aufnahme {n}"`.
4. `cargo test --release translation_files_match_the_interface` checks that
   each key is still in the interface and the placeholders match, and prints
   how many texts are still missing.

When the interface changes, make the template again and add the new keys.
