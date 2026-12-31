# Changelog

All notable changes to **Syllabary** are documented in this file.

## [0.4.3] - 2026-12-31

### Fixed
- **Encrypted & Permissions-Restricted PDF Support:** Backed PDF parsing with `hayro-syntax` so RC4/AES-encrypted PDFs with empty user passwords (owner-password restrictions) open automatically without error (`app/src/pdf_import.rs`, `app/src/pdf.rs`).
- **Password Prompt for Protected PDFs:** Added a `Password Required` modal dialog (`Dialog::PdfPassword`) and background loader prompt flow so user-password-protected PDFs can be unlocked, viewed, searched, and exported (`app/src/dialogs.rs`, `app/src/app.rs`, `app/src/pdf.rs`).
- **Modern PDF Image & Stream Filters (`JPXDecode`, `JBIG2Decode`, `CCITTFaxDecode`, `LZWDecode`):** Delegated stream and image decoding to `hayro-syntax` (including `Crypt` pass-through), fixed `/ImageMask false` misclassification, and avoided redundant PNG encoding of large opaque scanned pages by encoding them as JPEG (quality 85) (`app/src/pdf_import.rs`).
- **Resilient `hayro`-First Opening & Cached Rendering:** Switched `open_path` and `open_path_async_with_password` to open PDFs with `hayro` first (falling back to `fallback_pdf_doc` if Reflow import fails), cached loaded `Arc<Pdf>` handles and passwords in `PdfExactView` to avoid re-parsing per page/thumbnail/export, and switched exports to `export_organized_pdf_with_passwords` (`app/src/editor.rs`, `app/src/app.rs`, `app/src/pdf.rs`).
- **Invisible OCR Text Search & Selection (`3 Tr`):** Extracted rendering-mode-3 OCR text layers in Exact PDF view (`extract_editable_blocks*`) so scanned PDFs are searchable and selectable while keeping Reflow mode free of duplicate OCR text over full-page scans (`app/src/pdf_import.rs`).

---

## [0.4.2] - 2026-12-26

### Added
- **Linux Desktop Icon Bundle (`syllabary-linux-x86_64.tar.gz`) in GitHub Releases:** The Linux release workflow now publishes `syllabary-linux-x86_64.tar.gz` containing the `syllabary` executable, the 256×256 `syllabary.png` app icon, `syllabary.desktop`, and `LICENSE` alongside the standalone `syllabary-linux-x86_64` ELF binary (`.github/workflows/release.yml`).
- **EZInstall Linux Icon & Desktop Integration:** EZInstall (`releases/install.sh`) now automatically selects `syllabary-linux-x86_64.tar.gz`, installs `syllabary.png` into `~/.local/share/icons/hicolor/256x256/apps/io.github.asteng88.syllabary.png`, registers the XDG `.desktop` entry with the official app icon, and refreshes desktop/icon caches. Regenerated `releases/install.sh` and `releases/install.ps1` with the branded Syllabary icon.

### Fixed
- **Wayland / Linux Dock Icon Binding:** Set `.with_app_id("syllabary")` on the window viewport (`app/src/main.rs`) and embedded automatic `hicolor/256x256/apps/syllabary.png` icon installation into Linux file-association registration (`app/src/file_assoc.rs`) so both EZInstall and standalone Linux installs show the crisp Syllabary icon in docks, launchers, and Alt-Tab switchers.
- **Linux Auto-Updater & Arch Package Asset Filtering:** Updated `updater::find_executable_asset` on Linux to skip `.tar.gz`/archive/checksum assets and select the raw `syllabary-linux-x86_64` binary cleanly (`app/src/updater.rs`), and pinned `.github/workflows/arch-package.yml` to `--pattern 'syllabary-linux-x86_64'`.

---

## [0.4.1] - 2026-12-24

### Added

#### Multi-Page Document Layouts & Interactive Carousel View
- **Carousel Document View (Time Machine / Cover Flow Style):** Browse multi-page documents and Exact PDFs with the active editable page centered at full fidelity while **2–4 progressively smaller receding pages** fan out to the right (adapting dynamically to available viewport width). Scroll the mouse wheel / trackpad or click any receding page to smoothly animate it to the center for immediate editing as earlier pages glide to the left (`layout.rs`, `editor.rs`, `app.rs`).
- **Real Scaled Page Rendering & Depth Effects:** Side carousel pages render genuine scaled document content (text, highlights, tables, images, headers, and footers) via GPU-friendly `TSTransform` with painter's-order overlap, inner-edge occlusion shading, atmospheric depth dimming, hover elevation, and floating page badges (`editor.rs`).
- **Studio Carousel Navigation HUD:** Floating bottom capsule with symmetrically centered `"Page X of N"` counter, clickable quick-jump page dots (for documents up to 12 pages), and custom anti-aliased vector chevron arrow buttons inside circular hoverable controls (`editor.rs`).
- **Dedicated Status Bar Layout Icon Cluster:** Added custom duotone vector icons (`Icon::TwoPage` and `Icon::Carousel`) directly alongside **Full Page** and **Page Width** in the status bar (`icons.rs`, `chrome.rs`), plus matching entries in the **View** menu and Command Palette (`dialogs.rs`).
- **Smart Auto-Fit Zoom & View Mode Persistence:** Toggling **Two-Page Layout** or **Carousel View** automatically fits pages cleanly to the viewport, restores your previous zoom when returning to Single-page layout, and persists `PageViewMode` across sessions (`app.rs`).

### Fixed

#### Two-Page Layout & Document Tab UX
- **Reliable Two-Page Side-by-Side Layout:** Fixed two-page mode silently collapsing back to single-column layout at 100% zoom on standard laptop/desktop viewports for both reflowable documents and Exact PDFs (`layout.rs`, `editor.rs`, `app.rs`).
- **Accurate 2D Hit-Testing & Active Ruler Alignment:** Replaced single-axis page hit-testing with 2D nearest-page hit-testing in `Tab::hit` so clicking, selecting, and editing on the right-hand page lands accurately, and aligned the horizontal ruler and status bar page counter with whichever page (left or right) holds the caret (`editor.rs`, `chrome.rs`).
- **Always-Visible Document Tab Close (`×`) Button:** Document tab pills now always include a close `×` button—even when only a single document is open—so users can close any document cleanly in one click (`chrome.rs`).

#### macOS App Icon, DMG Packaging & Gatekeeper Fixes
- **macOS Native Retina App & Document Icons:** Fixed the GitHub Actions macOS workflow omitting `CFBundleIconFile` and `Contents/Resources/*.icns`; the CI pipeline now builds an Apple-native multi-resolution Retina `syllabary.icns` via `sips` + `iconutil` from the 1024×1024 master PNG and bundles all document-type `.icns` icons with `CFBundleDocumentTypes` in `Info.plist` (`.github/workflows/release.yml`).
- **Fixed macOS "Damaged Package / Eject Disk Image" DMG Bug:** Fixed two packaging flaws in the macOS release workflow:
  1. Staged `Syllabary.app` inside a parent `dist/dmg-stage/` directory alongside an `Applications` symlink instead of passing `Syllabary.app` directly to `hdiutil -srcfolder` (which previously flattened `Contents/` into the DMG root).
  2. Added extended-attribute stripping (`xattr -cr`), full bundle code-signing (`codesign --force --deep --sign -`, with automatic Developer ID signing & `notarytool` notarization/stapling when Apple signing secrets are configured), and strict `codesign --verify` + `hdiutil verify` checks in CI.
  - *Note for Apple Silicon macOS users:* Because open-source releases are ad-hoc signed without a paid Apple Developer ID notarization ticket, if macOS Gatekeeper warns on first launch after downloading via a browser, drag `Syllabary.app` to **Applications** and run `xattr -cr /Applications/Syllabary.app` once in Terminal (instructions are also included inside the DMG).

---

## [0.4.0] - 2026-12-24

### Added

#### PDF Studio Overhaul
- **PDF Reading Filters (`Original` | `Sepia` | `Night`):** Instant pixel-accurate theme filters in Exact PDF Read Mode (`pdf.rs`, `editor.rs`, `chrome.rs`) preserving crisp anti-aliased text and alpha transparency.
- **Live `Ctrl+F` Search & Direct Text Selection/Copy in Exact PDF Read Mode:** Search with yellow/orange match highlights, next/prev match jumping, and direct click-drag text selection + `Ctrl+C` copy directly over exact PDF pages (`editor.rs`, `dialogs.rs`).
- **PDF Page Thumbnail Rail & Page Organizer:** Left-hand visual thumbnail rail with page numbers, click-to-jump navigation, up/down page reordering, 90° rotation, page deletion, multi-page extraction to a new PDF, and PDF merging (`pdf.rs`, `editor.rs`, `chrome.rs`).
- **PDF Markup, Handwritten Signature Pad & Permanent Redaction (`pdf_annot.rs`):** Draw freehand highlights, boxes, notes, and permanent black redactions (which strip underlying PDF text runs on export), plus a reusable **Handwritten Signature Pad** modal with saved signatures that stamp and burn permanently into exported PDFs.
- **Two-Page Book Spread & Typewriter Focus Mode (`Ctrl+Shift+T`):** Side-by-side two-page book spread layout with automatic single-page fallback on narrow viewports, plus centered-caret typewriter focus mode (`layout.rs`, `editor.rs`, `chrome.rs`).
- **Side-by-Side Split View with Sync Scroll:** Open a second document tab beside the active document with a draggable split divider and optional synchronized scrolling (`app.rs`, `chrome.rs`).

#### Writing & Document Studio
- **Slash Command Palette (`/`) & Floating Selection Mini-Toolbar:** Type `/` on any line for instant block insertion (Headings, Callouts, Code Block, Table, Horizontal Rule, Date, Page Break), and select text to reveal a floating `B | I | U | S | HL | Link | Note` quick-format strip (`editor.rs`, `app.rs`).
- **GitHub-Style Callout / Admonition Blocks:** Full roundtrip support for `> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, and `> [!CAUTION]` with accent stripes, tinted cards, and Markdown import/export (`doc.rs`, `markdown.rs`, `editor.rs`, `app.rs`).
- **Syntax-Highlighted Code Blocks (`syntax.rs`):** Built-in tokenizer for Rust, Python, JavaScript/TypeScript, JSON, Shell, SQL, HTML/CSS, and C/C++ with an interactive language picker pill and one-click Copy button on the canvas (`syntax.rs`, `layout.rs`, `markdown.rs`, `editor.rs`).
- **Outline Section Reordering & Collapsible Headings:** Collapse/expand heading sections directly in the document and reorder entire heading sections from the Outline sidebar (`doc.rs`, `editor.rs`, `chrome.rs`).
- **Writing Analytics, Readability & Session Word-Goal Tracker (`analytics.rs`):** Flesch Reading Ease, Flesch-Kincaid grade level, estimated reading/speaking times, long-sentence jumper (> 30 words), and a live session word-goal progress bar with milestone toast notifications.
- **Document Compare / Redline Diff Mode (`diff.rs`):** Compare the active document against any open tab or Version History snapshot with word-level green insertions / red strikethrough deletions and per-paragraph **Keep Active** / **Revert to Reference** actions.
- **Templates Gallery & Reusable Text Snippets (`templates.rs`):** Built-in gallery of 6 structured document templates (Meeting Notes, Technical Manual, Project Proposal, Formal Letter, Modern Resume, Book Chapter) plus persistent auto-expanding text snippets (e.g., `;today`, `;sig`).
- **Live Markdown Source ↔ WYSIWYG Split Mode:** Edit raw Markdown side-by-side with live bidirectional synchronization to the WYSIWYG document canvas (`app.rs`, `chrome.rs`).
- **Smart Clipboard History Ring (`Ctrl+Shift+V`) & Footnote / Citation Manager (`writing_tools.rs`):** Persistent 20-item rich + plain clipboard history with search, interactive Footnote Drawer, and APA / MLA / Chicago / IEEE in-text citation and bibliography generator.

#### Anchored Inline Images & Smart Chip Customization
- **Anchored / Joined Inline Images (`ImageAnchor`):** Join pictures directly to paragraphs (`Block`, `Join Left`, `Join Right`, `Inline`) with vertical alignment (`Top` / `Mid` / `Bot`), magnetic drag-to-reanchor onto any paragraph so pictures always travel with their connected text, and WYSIWYG PDF export (`doc.rs`, `layout.rs`, `editor.rs`, `pdf.rs`).
- **Picture `Copy Size from ▾`:** Match any picture's exact dimensions (or aspect-locked width) to any other picture in the document from the Floating Image Studio Bar (`doc.rs`, `app.rs`).
- **Smart Chip Style & Color Designer + 30-Glyph Picker (`smart_chip.rs`):** Full per-chip customization including icon on/off toggle, **30 curated clickable glyphs** (plus custom glyph input), color block palettes, **transparent (no pill background)** mode, RGB color pickers, gradient pill fills, and font/size/bold/italic/underline/caps formatting—available both in the Designer modal and the live in-document `Chip:` popover.

### Fixed
- **Enter Exits Block Formatting:** Pressing `Enter` inside Callouts, Block Quotes, Code Blocks, Headings, or shaded/bordered blocks now cleanly resets the new paragraph to Default Text (`doc.rs`, `editor.rs`).
- **Transparent Smart Chips Stay Editable:** Added persistent `CharStyle::chip_id` tracking so choosing **No pill background (transparent)** keeps smart chips recognized and editable whenever the caret is inside them (`doc.rs`, `smart_chip.rs`, `app.rs`).
- **Floating Selection Strip Toggle Fix:** Fixed the floating `B / I / U / S / HL / Link / Note` strip unmounting on mouse-down before `.clicked()` could fire by gating visibility on active canvas drag-selection (`Tab::is_dragging_selection`) instead of raw `primary_down()` (`editor.rs`, `app.rs`).
- **Right-Click Menu Overlap on Smart Chips:** Automatically hides the floating `Chip:` quick-style popover whenever the canvas right-click context menu is open (`editor.rs`, `app.rs`).
- **Vertical Centering of Smart Chip & UI Emoji Glyphs:** Implemented ink-bounds vertical centering in Smart Chip pills (`smart_chip.rs`) and calibrated UI emoji fallback vertical offsets (`fonts.rs`) so icons align dead-center vertically with adjacent text across menus, pickers, and pills.
- **PDF Thumbnail Sidebar Growth Loop & Status Page Count:** Fixed the left PDF thumbnail rail infinitely growing wider from left to right and corrected status bar page counts in Exact PDF mode (`chrome.rs`, `editor.rs`).
- **Modal Window Sizing & Segmented Pill Switchers:** Fixed text overlap in segmented pill switchers by dynamically measuring option widths (`wide_segmented_pill` and `modernrust::segmented_pill`), enforced comfortable default and minimum sizes across all modal windows (Templates Gallery, Footnotes & Citation Manager, Clipboard History, Document Compare, Writing Analytics, Smart Chip Designer, Signature Pad, and Settings & Dependency Manager), and fixed the Smart Chip Designer preview expanding vertically.
- **Linux / Cross-Platform Builds:** Exposed `markdown::from_markdown` outside `#[cfg(test)]` and verified zero compiler warnings on both Windows and Linux (Fedora).

---

## [0.3.1] - 2026-12-23

### Added
- **Smart Justification (Paragraph Composer):** Knuth-Plass-inspired multi-line paragraph composer that eliminates whitespace rivers, with a **Full / Smart** justification toggle in Settings and a dedicated Smart Justification toolbar icon.
- **ModernUI Menu Bar & Duotone Icon Switch:** Upgraded top-level menus with ModernUI icons and added a live Duotone icon toggle in Settings.
- **Crisp Font & MSAA Rendering:** Improved text crispness and high-DPI rendering fidelity across Markdown and rich documents.

### Fixed
- **CI macOS Runner Resilience:** Isolated the `macos-latest` CI job with `continue-on-error` so GitHub Releases publish reliably when Windows and Linux builds succeed.

---

## [0.3.0] - 2026-12-22

### Added
- **ModernUI Unified Theme System & Dependency Manager:** Upgraded to `egui 0.37` + `ModernUI` (`modernrust`) with live theme switching, Settings & Dependency Manager with live streaming logs and `scripts/update_deps.ps1`, optional startup splash screen toggle (default off), GFM Markdown rendering improvements, and automated GitHub Actions multi-platform release builds (Windows, Linux, macOS).

---

## [0.2.8] - 2026-11-29

### Added
- **Native Microsoft Word 97–2003 (`.doc`) Read & Write Support (`doc_legacy.rs`):**
  - Added a 100% pure-Rust, zero-dependency OLE2 / CFBF (v3 & v4, including Mini-FAT) and MS-DOC binary reader and writer.
  - Preserves text (both compressed CP1252 and full Unicode UTF-16LE), character formatting (`CHPX`: bold, italic, underline, strikethrough, font size, RGB/legacy colors, highlights), paragraph formatting (`PAPX`: alignment, Heading 1–6 outline levels, spacing before/after), page breaks, and hyperlinks (`HYPERLINK` fields).
  - Automatically detects and opens RTF (`{\rtf`) or DOCX (`PK\x03\x04`) files saved with a `.doc` extension.
  - Integrated `.doc` across **Open**, **Save / Save As**, **File → Download → Microsoft Word 97–2003 (.doc)**, Command Palette (`Alt+/`), Windows & Linux file associations (`application/msword`), `syllabary.desktop`, and the cross-platform installer.

---

## [0.2.7] - 2026-11-26

### Added
- **Animated Studio Splash Screen (`splash.rs`):**
  - Added a custom animated obsidian studio splash screen on startup featuring breathing amber/magenta/indigo aurora glows, typographic drafting grid & print registration marks, diagonal glass entrance sheen, glowing Syllabary emblem, amber-to-magenta animated progress bar, and author signature (`Created by asteng88 — station88retro.com`, with clickable link).
  - Smoothly fades in and out automatically, or dismisses immediately on click / `Esc` / `Enter` / `Space`.
  - Added author attribution (`asteng88 — station88retro.com`) and a **"Show Splash Screen"** replay button to **Help → About Syllabary**.

---

## [0.2.6] - 2026-11-26

### Added
- **Non-Blocking Background Document Loading & Live Progress Bar:**
  - Moved document reading, parsing, PDF page interpretation, `hayro` page setup, and editable PDF text block extraction onto a background worker thread (`open_path_async` / `poll_doc_load` in `app.rs`, `read_with_progress` / `extract_editable_blocks_with_progress` in `pdf_import.rs`, `attach_prepared_pdf_view` in `editor.rs`).
  - Added a centered, theme-aware loading progress card with a spinner, filename, animated percentage progress bar, live per-page status readout, and elapsed timer so large documents (especially multi-page PDFs) no longer freeze the window or trigger OS `(Not Responding)` warnings.

---

## [0.2.5] - 2026-11-26

### Added
- **Full Linux & Fedora Port:**
  - Added a pure-Rust offline Hunspell spell-checking backend (`spellbook`) on Linux (`spell.rs`) that automatically loads system dictionaries from `/usr/share/hunspell`, `/usr/share/myspell`, and `~/.local/share/hunspell` and persists custom words to `~/.config/Syllabary/custom_dict.txt`.
  - Added Linux/Fedora font discovery (`fonts.rs`), including `~/.local/share/fonts`, `/usr/share/syllabary/fonts`, Fedora emoji/symbol paths (`google-noto-emoji-color-fonts`, `dejavu-sans-fonts`, `gdouros-symbola`), and automatic bundled open-source font fallbacks when Windows system fonts are absent.
  - Implemented per-user Linux XDG file associations (`file_assoc.rs`) and updated `syllabary.desktop` with `.wpx` and `.odt` MIME types.
  - Guarded Windows-only resource compilation in `app/build.rs` and added clear read-only install messaging in `updater.rs` for RPM/Flatpak installs.
- **Cross-Platform Syllabary Installer (`installer/`):**
  - Built a standalone native GUI installer (`syllabary-installer.exe` for Windows, `syllabary-installer-linux` for Linux/Fedora) with a dedicated Obsidian + Emerald download-badge installer icon.
  - Downloads the latest GitHub release over HTTPS with live progress and SHA-256 verification (plus a local-binary fallback).
  - Installs to standard per-user paths (`%LOCALAPPDATA%\Programs\Syllabary` on Windows, `~/.local/bin/syllabary` on Linux with `chmod +x` and SELinux `restorecon`), registers Syllabary in **Applications → Office** on Linux and **Start Menu / Installed Apps** on Windows, optionally creates a Desktop shortcut and default file associations, and supports one-click updating and uninstalling.

---

## [0.2.4] - 2026-11-25

### Added
- **OpenDocument Text (`.odt`) Full Import, Edit & Export Support:**
  - Added a pure-Rust ODF 1.2 (ISO/IEC 26300) `.odt` reader and writer (`odt.rs`) supporting document metadata (`meta.xml`), page dimensions, margins, named styles, headers/footers (`styles.xml`), headings, paragraphs, character formatting, hyperlinks, bulleted & numbered lists, tables, and embedded images (`content.xml` + `Pictures/`).
  - Integrated `.odt` across **Open**, **Save / Save As**, **File → Download → OpenDocument Text (.odt)**, the Command Palette, and Windows file associations.
- **Settings Side Panel & One-Click Default App Registration:**
  - Moved **Settings / Preferences** (`Tools → Settings / Preferences…`) out of a modal dialog into a docked, scrollable right-hand studio side panel (`RightPanel::Settings`).
  - Added a **Default App & File Associations** section (`file_assoc.rs`) with per-extension checkboxes (`.wpx`, `.docx`, `.odt`, `.pdf`, `.gdoc`, `.md`, `.rtf`, `.txt`), **Select All / Clear**, live **Default** status badges, and a **"Set Syllabary as Default App"** button that registers per-user (`HKCU`, no admin required) ProgIDs, icons, `Capabilities`, and `RegisteredApplications`, then refreshes Explorer via `SHChangeNotify`.
  - Added an **"Open Windows Default Apps…"** shortcut (`ms-settings:defaultapps`) and automatic detection of Windows `UserChoice`-protected extensions (such as `.pdf` or `.docx`).

---

## [0.2.3] - 2026-11-25

### Added
- **Independent Headers & Footers Side Panel (No Popups):**
  - Moved **Headers & Footers** and **Page Setup** out of modal popups into docked right-hand studio side panels (`RightPanel::HeadersFooters` and `RightPanel::PageSetup`) with live on-page updates and a 3-page preview readout.
  - Added independent page-scope rules (`HfScope`: **All pages**, **First page only**, **Odd pages only**, **Even pages only**) and independent **Different first page** toggles (`header_first` / `footer_first`) for headers and footers.
  - Added one-click quick-insert chips and dynamic auto-filling tokens: **Page #** (`{page}`), **Page X of Y** (`Page {page} of {pages}`), **Strictly Confidential**, **Confidential — Internal Use Only**, **DRAFT**, **Date** (`{date}`), and **Title** (`{title}`), rendered consistently across the live canvas, print rasterizer, and `krilla` vector PDF export.
- **ModernRust UI Library Integration (`P:\ModernRust`):**
  - Integrated the standalone **`ModernRust`** crate for Windows 11 Fluent components: animated semantic `ToastStack` (with countdown progress bar), Fluent `PromptBox` confirmations, gliding `[ Read | Edit ]` segmented pill, `fluent_switch` toggles, quick-insert `chip` pills, `side_panel_header`, and docked `edge_collapse_tab`.
  - Upgraded **53 toolbar, chrome, and editorial icons** (including **B**, *I*, U, S, Text Color, Highlight, Lists, Indents, Line Spacing, Clear Format, Clipboard, Format Painter, Spell Check, Image, Star, Quote, Code, Save, Print, PDF, Table, Headers, Moon, Sun, Settings, Undo/Redo, Align) to ModernRust's persistent `24×24` SVG + `resvg` HiDPI renderer.

### Fixed
- **Toolbar Pill Centering:** Balanced the toolbar container's vertical margins (`Margin::symmetric(14, 6)`) so the floating toolbar pill sits vertically centered between its top and bottom border lines.

---

## [0.2.2] - 2026-11-25

### Added
- **In-Place PDF Text Editing (`Read` / `Edit` Modes):**
  - Added an explicit segmented **`[ Read | Edit ]`** toggle in the top header bar for opened PDFs.
  - **Read mode** renders the clean, pixel-accurate PDF via `hayro` (including any in-place edits, with no editing chrome).
  - **Edit mode** overlays clickable text blocks extracted directly from the PDF's own positioned text spans (`pdf_import::extract_editable_blocks`) with sampled background patching.
  - **PDF Editor Right Side Panel** (with docked `‹`/`›` collapse tab): **+ Add Text Box**, **Undo / Redo**, font size (`A−` / `DragValue` / `A+`), **Bold**, *Italic*, **Alignment** (`Left`, `Center`, `Right`, **`Justify`**), text color swatches, exact `X` / `Y` / `Width` controls, **Delete Text Block**, and **Convert to Reflowable Doc** escape hatch.
  - **Direct Canvas Manipulation:** Floating **`⋮⋮ Move`** drag handle and right-edge **width resize handle** on selected PDF text boxes with live `X`/`Y`/`W` coordinate badges and full Undo/Redo (`Ctrl+Z` / `Ctrl+Y`).
  - **Vector-Text PDF Saving (`Ctrl+S` / Export PDF):** `pdf::export_edited_pdf` uses `krilla` to combine the high-DPI original PDF background, clean background patches over moved/edited/deleted blocks, and real searchable, wrapped, aligned/justified vector text, automatically refreshing Read mode on save.
- **Table Cell Math Target Picker:**
  - Added three ways to change the calculation target to any cell in the table: a **Target Cell** dropdown, a **`🎯 Pick Target in Grid`** toggle, and right-clicking any cell in the preview grid, with automatic self-reference prevention and `ABOVE`/`LEFT` adjustment.
- **Explicit State Machines (Reliability & Architecture):**
  - Refactored four implicit state machines into explicit Rust enums: `CanvasDrag` (canvas pointer/resize/cell selection), `CloseFlow` (tab-close & app-quit confirmations), `RightPanel` (mutually exclusive Comments & Version History drawers), and `BlockKind` (canonical paragraph block classification), plus `PdfMode` and `PdfBlockDrag`.

### Fixed
- **Table Editing & Navigation:** Fixed `Tab`/`Shift+Tab` grid navigation (with automatic row append at the last cell), `Up`/`Down` arrow movement across rows, `Backspace`/`Delete` cell-boundary guards, and `doc_id` focus lock so the cursor never jumps unexpectedly to adjacent cells.
- **Window Unmaximize Layout Collapse:** Fixed the top toolbar expanding vertically and collapsing the document canvas when transitioning from fullscreen/maximized to a smaller window.
- **PDF Edit Deselect Crash:** Fixed a re-entrant `egui` `Fonts` lock panic when clicking or double-clicking outside an edited/added PDF text box by laying out galleys before painting.
- **Chrome & Icons:** Removed the redundant top-left pen icon and cleaned up the dark-mode crescent moon icon (`Icon::Moon`) to render smoothly without concave polygon artifacts.

---

## [0.2.1] - 2026-11-24

### Added
- **DOCX / PDF / GDOC / Markdown Accuracy Overhaul:** Word `hhea`/`OS/2` line metrics with metric-compatible font twins, full pagination rules (`keep_next`, `keep_lines`, `widow_control`, `cant_split`, `is_header`), `pulldown-cmark` CommonMark/GFM reader, `krilla` true vector PDF export, and `hayro` pixel-accurate Exact PDF View.
- **App Icon Suite & Windows File Associations:** Obsidian Serif `S` application icon and 7 Cobalt Nib document icons (`.wpx`, `.docx`, `.pdf`, `.gdoc`, `.md`, `.rtf`, `.txt`) with Windows registration script.
- **Single-Source `VERSION` & Direct GitHub Auto-Updater:** Built-in GitHub Releases update checker, SHA-256 verification, and seamless self-update.
