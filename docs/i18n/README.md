Catalogs are UTF-8 `i18n/<tag>.msg` files. English owns the key list.
Add a stable semantic key, translate it, then run:

    python3 scripts/i18n-check.py
    python3 scripts/i18n-ios.py
    python3 scripts/i18n-android.py

The catalog check compares keys and argument names in English, Japanese and Spanish. Both phone generators accept `--check` to detect stale output. Commit the generated files with the catalogs.

Each entry is `key = message`. Blank lines and # comments are ignored.
Leading/trailing whitespace is trimmed; use \s for significant spaces,
\n for a newline, and \\ for a backslash. Unknown escapes fail.
Keys contain lowercase letters, digits and dots; each segment starts with a
letter and cannot be a keyword. Rewording preserves a key's meaning.

Messages support {name}, {name, number}, plural and select choices:
`{n, plural, =0 {None} one {# item} other {# items}}`.
Both choices require other; nesting works. # formats the nearest enclosing
plural number; outside plurals it is literal. Apostrophes quote before {}#|;
'' is an apostrophe; don't remains literal.
Every locale uses the same argument names. number/plural make an argument Nat;
select makes it String; plain placeholders inherit the cross-locale kind.
Combining Nat and select for one argument is an error.

The iOS generator writes `mobile/ios/Shared/TrCatalog.swift` and the English, Japanese and Spanish `InfoPlist.strings` files. The runtime is in `mobile/ios/Shared/Tr.swift`.

## Historical notes on the retired bridge

Native views take the canonical `locale` tag carried in their screen. The bridge
caches this tag from `native_locale` when device settings change; it uses
the same normalization and preview gate as hub-backed screens. It also keeps the
unpaired list in this language. Old cached screens omit the optional tag and
render English until the bridge provides a fresh screen. Device Settings and
the tab bar are migrated first; other native copy is still being extracted.

Local heavy validation uses bp-admit with an honest memory/CPU reservation;
Boat remains preferred for combined check/proof/test jobs. The earlier global

Native pairing/scanner/hub connection screens also use the generated catalog,
including connection phase selects and whole hub-detail/accessibility messages.
They read the resolved screen locale even before a hub is paired. Native iOS
connection relative dates and counts use that locale explicitly. OS camera
permission descriptions and the remaining native views are separate extraction
work; Japanese remains preview-only.

Native file/review/task/space controls read the same resolved tag through
`EnvironmentValues.backplaneLanguage` on iOS and `LocalBackplaneLanguage` on
Android, provided by the root screen. They default to English for old screens;
all OS/override/preview policy remains in . iOS also supplies that locale to
SwiftUI's built-in controls. PDF fetches retain failure kinds and HTTP codes,
then translate during rendering; changing language does not repeat the fetch.
Task result status uses known protocol ids and preserves unknown result text.
File names, comments, checklists, space contents and task names remain content.

Native viewer controls (layers, history/comparison, mechanical renders and
inspector actions) use the same resolved locale context. UIKit comment pins
include the language in their accessibility-label cache; the no-Metal label
also updates on a language switch. Camera/render geometry stays independent
of language. Sheet/layer/file names and agent text pass through unchanged.
Native build/catalog checks cover these changes; device visuals remain pending.

Native bot/room forms, routine controls, connection forms and their lists
use generated messages too. Routine next/last text and per-hub create menus
are complete messages; names, memory, prompts, posts, URLs and account data
remain content. Schedule examples keep the supported English parser syntax
in Japanese; this extraction does not introduce a Japanese schedule parser.
The Google brand name stays unchanged. Native device visuals remain pending.

Native project/thread chrome, search, model/effort controls, composer hints
and sending states use generated messages. Folded shelf counts retain raw
English digits and use stable selection instead of matching English labels.
Android snackbar effects include the locale so Dismiss refreshes when it
changes; error content remains unchanged. Native runtime/device review is pending.

Native thread cards, copy/select menus, attachments, diff/search panels and
terminal controls use generated messages. Complete accessibility/fold labels
retain raw text, file names, questions and terminal titles. Android sheet
default Close resolves in composition from the current locale; explicit labels
are preserved. Terminal bytes, keys and metrics stay unchanged. Git, keycaps
esc/tab and the glyph metric M are technical identifiers, kept literal.
Device visuals/live interaction remain pending; Japanese stays preview.

Catalog metadata (key and missing-translation lists) is emitted in bounded
chunks and joined with tail calls. This avoids a JavaScript build stack
overflow as catalogs grow, while keeping sorted keys and fallback metadata
unchanged. The HTML-backend regression exercises 4,097 keys and a large
missing list, checking every entry and its order. Native output and message
lookup stay unchanged by this metadata representation.

Native Home and Status sections resolve labels from the current screen locale.
Idle remaining counts and uber-card accessibility use full messages with raw
values; platform-specific English counter labels remain distinct. The proposed
Japanese uberbot term remains メインボット pending the final linguistic review.

Android notification channel display names refresh on a resolved screen locale
change. Channel IDs and importance remain stable, preserving notification
preferences. Startup uses English until screen resolves device locale.

The camera permission purpose is `native.permission.camera`. The catalog
compiler generates `mobile/ios/Info.plist` from `Info.plist.in`, retaining the
English fallback, and writes en/ja `InfoPlist.strings`. Edit the catalog/template,
then regenerate. OS resource messages must be nonempty literal text, without
ICU interpolation or selection.

[iOS chooses localized property-list strings using its language preferences](https://developer.apple.com/library/archive/documentation/General/Reference/InfoPlistKeyReference/Articles/AboutInformationPropertyListFiles.html).
in-app language override does not change that OS preference. Japanese
permission resources can therefore follow iOS language independently of the
in-app preview gate; live prompt/device verification remains pending.

Upload failures carry additive `uiError`/`uiDetail` metadata for network,
generic, incomplete-body and attachment-cap failures. English `text` remains
for older clients. Web, Electron and phone projections translate held failures
at display time, including after a locale switch; unknown server/OS text stays
content. Attachment limits follow the current hub setting. The iOS producer
already sends the stable network ID; Android and the browser use the same ID.

## Android

`python3 scripts/i18n-android.py` writes `mobile/android/.../Msg.kt` from en.msg, ja.msg and es.msg (`--check` fails on stale
output): every message as written, a typed accessor per key (`Msg.settings_lang`, `Msg.thread_count(n)`) and the reverse
table. `Tr.kt` renders the ICU subset at run time and holds the language: Settings, Language (Automatic, English, 日本語, Español,
kept on the device; Automatic follows `ja` and `es`, otherwise English). Text the hub sends for display goes through
`Tr.t(text)`: an exact English catalog message, or a templated one matched with its arguments, comes back in the selected language;
anything else (names, paths, agent text) as it came. New Android keys go under `# ---- android: new entries go here ----`
as `android.*` (the hub's own display strings as `android.hub.*`). `scripts/check-android-i18n.py` (run by every Gradle
build and by CI) fails on a bare English literal handed to what draws text; technical literals sit in
`mobile/android/i18n-allow.txt` with a reason.
