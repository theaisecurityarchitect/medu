# Threat model

A document is JSON written by somebody else, often an AI agent that may have
been taken over or misled. The same goes for the data filled into it and for
the pictures, fonts, drawings, tables and sources it names. The goal is that
such input can do nothing but make a document: it reaches no file and no
network, ends within its limits, and the one who asked for the document can
tell what is in it.

## Who is trusted

| Party | Trust |
|---|---|
| Document (JSON), theme | **None.** Says what the pages hold, and nothing about where files are read or written. |
| Data for a template, CSV | **None**, and less than the document: data gives texts and numbers, never elements, formulas or placeholders. |
| Pictures, SVG, fonts, citation styles, BibTeX, attachments | **None.** They may come from anywhere. |
| Caller (a program that uses the crate, or whoever types the command) | Full trust. Chooses the files handed over, the limits, the fonts and the output. |
| Dependencies | Trusted as code. Their licences, sources and known holes are checked, their behaviour is tested from the outside. |
| Reader of the PDF, SVG or HTML | Has to be protected from what the document holds, not the other way round. |

## Threats

✅ controlled and tested, ◐ partly, ☐ open.

| ID | Threat | Control | Test | Status |
|---|---|---|---|---|
| M1 | A document names a file of the machine (`/etc/passwd`, `../key`) as picture, source or attachment | The library never opens files. Names are looked up in the set the caller handed over; the command adds only what `--file` names | `a_picture_that_was_not_handed_over_is_an_error`, `files_are_handed_over_by_name` | ✅ |
| M2 | A document loads something from the network, also from within an SVG or by an XML entity | There is no network code. References in drawings lead only into the same drawing; entities of an SVG stand for plain text and never for a file, and other XML with a document type is refused | `hostile_drawings_are_refused_or_stay_small`, `what_cannot_be_drawn_is_said` | ✅ |
| M3 | Data becomes part of the document: an element, a placeholder, a formula | Data is filled in once and never read again; objects with a `type` are refused; in formulas its signs are taken as text | `data_brings_no_elements`, `data_stays_text_in_formulas`, `formulas_put_together_with_data_are_refused`, `what_was_mixed_is_known_wherever_it_ends`, `what_an_expression_joins_is_mixed`, `objects_can_be_refused_altogether`, `the_guard_sees_every_value_where_it_is_asked` | ✅ |
| M4 | A template never ends or fills the memory | No loops without a list, no recursion; every step, value, parameter and text counts against a limit; a deadline | `limits.rs` in `medu-template`, `template_limits_apply`, `parameters_are_bounded`, `text_cannot_be_hoarded` | ✅ |
| M5 | Deep nesting overflows the stack | A limit of depth, checked while reading; the work runs on a thread with 64 MB of stack | `limit_depth`, `long_chains_need_no_deep_stack`, `clips_may_be_nested_to_the_limit` | ✅ except in WebAssembly, see M20 |
| M6 | Layout never ends: page numbers that chase each other, scaling inside scaling, huge tables | Limits for rounds, pages, paragraphs, formulas and time | `limit_rounds`, `limit_pages`, `limit_time`, `nested_scaling_is_not_exponential`, `slow_inputs_stay_fast`, `huge_texts_and_lists_stop_in_time` | ✅ |
| M7 | Broken or changed JSON crashes the reader | Everything is decoded into checked types; numbers out of range are refused; a panic becomes an error | `broken_bytes_never_crash`, `changed_examples_never_crash`, `hostile_values_are_errors_not_crashes` | ✅ for the changes tried; see M21 |
| M8 | Pictures that unpack to gigabytes, or are damaged | Size is read before pixels; limits for one picture and for all; decoders in Rust | `limit_picture_pixels`, `damaged_pictures_never_crash` | ✅ |
| M9 | Drawings that blow up: entities, references to references, masks, filters, packed files, style sheets | A budget for parts and pixels, one for style sheets, limits while unpacking, no scripts | `hostile_drawings_are_refused_or_stay_small`, `heavy_style_sheets_and_markers_end_in_time`, `files_of_all_kinds_are_read`, `changed_drawings_never_break_the_reader`, `many_shadows_are_drawn_coarser_and_never_fail` | ✅ |
| M24 | Diagrams that are huge, tangled, or carry HTML, scripts, links or addresses of pictures | Iteru reads them within its own limits and what is left of the time; its result goes through the reader for SVG (M9) like a file from outside. Scripts and HTML are dropped, links are not taken over, nothing is loaded | `hostile_diagrams_end_in_time`, `diagrams_load_and_run_nothing` | ✅ |
| M25 | A PDF whose page is shown: bombs, parts that draw themselves, damaged fonts, scripts, links, hidden words | Nothing is copied; what is seen is drawn anew, so that scripts, links, forms and hidden content stay behind. Every part is measured before it is unpacked, through each of its filters, pictures by the size within their own data, scanned ones by trying how much they paint, and what a page costs is counted before it is drawn, with each use of a part and what it takes over from its surroundings; limits for things, outlines, depth, programs for colours and time. Fonts are tried before they are used. Tried with 34 000 changed files without a crash | `only_what_is_seen_comes_along`, `bombs_are_found_before_they_are_unpacked`, `parts_that_hold_others_are_measured_first`, `the_ways_around_the_measures_are_closed`, `what_a_page_costs_is_known_before`, `scanned_pictures_that_paint_too_much_are_left_out`, `words_that_nobody_sees_stay_behind`, `notes_and_hidden_layers_stay_behind`, `content_that_repeats_itself_ends`, `a_font_that_cannot_be_written_becomes_outlines`, `masks_and_gradients_that_are_used_often_take_their_time_once`, `changed_files_never_crash` | ✅ for the changes tried; see M21 |
| M26 | A picture with a damaged, huge or wrong colour profile | It is unpacked up to 4 MB, read and tried before the picture is placed, and left out with a warning if it is no good, damaged, there twice or where none belongs. The file then holds the one profile that was read or none, also photos within PDFs, and nothing from behind its end; none goes into a PDF unread | `a_profile_that_is_no_good_is_left_out`, `a_file_holds_the_one_profile_that_was_read`, `photos_keep_the_colours_the_pdf_says`, `damaged_profiles_never_crash` | ✅ a good profile stays whole and may name the screen or machine it was made for; pictures of letters in a font that is handed over are not looked at |
| M10 | Damaged or hostile fonts | Read and shaped in Rust without `unsafe` in Medu; unusable ones are refused. Tried with 140 000 changed files without a crash | `damaged_fonts_never_crash`, `a_font_without_measures_is_not_used` | ✅ for the changes tried; see M21 |
| M11 | Citation styles, BibTeX and formulas that expand without end | Limits for works, macros, signs and steps | `macros_that_grow_without_end_stop`, `broken_styles_are_refused`, `odd_styles_do_no_harm`, `odd_formulas_do_no_harm` | ✅ |
| M12 | A link runs a program or opens a local file (`javascript:`, `file:`) when the reader clicks | Only `http`, `https`, `mailto` and `tel` become links, in PDF, SVG and HTML. The address may still be a trap: it is shown by the reader program, not checked by Medu | `only_harmless_links_leave_the_document` | ✅ |
| M13 | Text breaks out of the SVG or XML that Medu writes | All text is escaped, letters in SVG are outlines, pictures are written anew as data | `svg_is_sound`, `the_xml_is_well_formed_and_goes_into_the_file` | ✅ |
| M30 | An HTML file from Medu runs or loads something, or shows what its author did not write | There are no scripts, no styles from the document and no addresses but those of links (M12). All text is escaped; names of fonts are reduced to harmless signs, colours and sizes are written from numbers. A policy within the file forbids the browser to load, run or send anything. Text that could not be seen on its ground gets another colour | `web_pages_run_and_load_nothing`, `web_pages_show_all_their_text` | ✅ |
| M14 | Attachments that pretend to be something else or overwrite files when saved | Names are plain file names without folders, control or direction signs; the content is not judged | `names_of_attachments_do_not_mislead`, `bad_attachments_are_refused_with_their_place` | ◐ a virus in an attachment stays one; attach only what you know |
| M27 | Words that were blacked out can still be found in the file, or are given away by the length of the bar | What `redact` hides is dropped while the document is read, before anything is laid out, so that no later step can show it; bars grow in coarse steps | `what_is_blacked_out_is_nowhere` | ◐ the JSON, attachments and pictures handed over still hold what they hold |
| M28 | Somebody reads an encrypted PDF without its password | AES-256 with a random key and a random beginning for each text and stream, the slow sum of PDF 2.0 over the password; keys and salts come from the system, never from the document or the clock, and without them nothing is written. Names and numbers, which the format leaves readable, are packed into encrypted streams; the number of the file is drawn, not counted from its content. No message names a password; one that programs could read in different ways is refused | `encrypted_files_open_with_their_password`, `nothing_readable_is_left_in_an_encrypted_file` | ◐ a short password can be guessed; `allow` is a request; number, kind and size of the parts stay visible, also the pixels of pictures and the media types of attachments; a changed file is not noticed, which is what signatures are for |
| M29 | A signature that says less than it seems: a part of the file it does not cover, a key that does not fit, a file that was prepared for it | It covers everything but its own bytes, also what earlier signers added; the key has to fit the certificate, which has to be valid at that time; the certificate is named within what is signed, so that nobody can exchange it. Files are only added to, and read with limits; a file is signed only if each of its bytes belongs to a known part and each part can be read in one way, so that nothing lies in it that another program could show instead. Keys come as files of their own, never from a document, and no message shows them | `signatures_cover_the_whole_file`, `signatures_that_cannot_be_are_refused`, `files_that_can_be_read_in_two_ways_are_not_signed`, `a_second_signature_does_not_repeat_the_first_field` | ◐ whether a certificate is trusted or was taken back is not looked at; the time is what the computer says; what a document shows can still depend on the program, as with every PDF |
| M15 | **Words that people do not see but programs read**, such as orders for the next AI | Hidden elements are not written at all. Text outside the page, cut off, see-through, below one point or in the colour of what is behind it is reported, also if only a fifth of it can be seen, behind outlines and masks, after colours are mixed, on lines, dashes, and parts side by side, in paints and grounds whose colours are all like it but for small parts, and within drawings and pages of PDF files; where there is too much to look at, a warning says that too. So are signs that turn the order of letters and letters that are never shown | `hidden_content_leaks_nowhere`, `text_that_cannot_be_seen_is_reported`, `words_that_people_do_not_see_are_reported`, `words_behind_something_are_reported`, `words_in_the_colour_of_what_is_behind_them_are_reported`, `a_fair_part_of_a_text_has_to_be_seen`, `text_of_the_colour_of_a_tight_or_mixed_ground_is_reported`, `text_is_compared_with_what_is_really_behind_it`, `signs_that_mislead_are_reported` | ◐ a warning, not an error; not found are: text under a picture or a shape, text on large letters of its colour, letters pushed into each other, text on a picture or a place of a gradient that has its colour, a value of a form that differs from the choice it is shown as, and text whose colour differs from the ground by more than 3 % |
| M16 | The visible sum of an invoice and the one in its XML differ | `total` is compared with the XML; the ready-made invoice fills both from the same data | `wrong_invoices_say_what_is_wrong`, `the_example_says_the_same_twice` | ◐ `total` is what the author says the pages show; Medu does not read the pages. An XML made elsewhere is attached without a check of its sums |
| M17 | Photos tell where and when they were taken; the PDF tells who made it | Exif, XMP, comments, previews and what follows the picture are left out. The PDF names only Medu and what `info` says; no account, path, host or clock | `photos_do_not_tell_where_they_were_taken`, `same_input_same_bytes` | ✅ for pictures; attachments go in as they are |
| M18 | Messages with words of the document control the terminal | Control and direction signs are written as codes | `documents_cannot_write_to_the_terminal` | ✅ |
| M19 | The document chooses where the output goes | It cannot. The command writes only to `-o`, and nothing if the document is not valid; a file that is there is replaced, as with other tools | `invalid_documents_write_nothing` | ✅ |
| M20 | Medu in WebAssembly or with several documents at once | Limits hold for one document. One hostile document may take up to about 1 GB and 30 seconds for each stage | | ◐ whoever serves many people has to limit how many run at once, and should do the work in a process of its own. In WebAssembly there is no thread with a deep stack, and a panic ends the module: set `max_depth` low |
| M21 | A mistake that the fixed random changes do not find | The tests change examples, pictures, drawings and fonts in fixed ways; `MEDU_MUTATIONS=3000` tries more | | ☐ no fuzzing guided by coverage yet |
| M22 | A malicious or abandoned dependency | Few of them, a lock file, `cargo deny` before each push (licences, sources, known holes); `unsafe` is forbidden in Medu's own crates | `unsafe_code = "forbid"` | ◐ dependencies may hold `unsafe` code and are not read line by line |
| M23 | CSV whose numbers are read wrongly, by a thousand or a date | What can be read in two ways is refused until the caller says which | `what_can_be_read_in_two_ways_is_asked_for`, `a_remark_makes_no_small_amounts` | ✅ |

## What a hijacked agent can still do

It writes the document, so it can write what is wrong: another account number,
another sum, a false statement in good typesetting. No program can tell. What
helps is to keep the document and the data apart: a template that was checked
once, data from your own systems, and an agent that chooses but does not write
the numbers. Compare what matters (`medu invoice` gives the XML, `medu expand`
the filled document) and read the warnings before a document goes out.

## For those who build on Medu

- Treat a warning as a reason to look, above all those on text that cannot be
  seen.
- Hand over only the files this document may show. Whatever is handed over
  can appear in it.
- Keep the limits, or lower them. Set how many documents run at once.
- A PDF made from hostile input is as trustworthy as its author, not as Medu.

## Assumptions

- The machine, the compiler and the crates in the lock file are sound.
- Whoever calls Medu may read the files that are handed over, and write where
  the output goes.
