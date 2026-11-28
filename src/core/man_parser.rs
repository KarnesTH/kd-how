const NAME_SECTIONS: &[&str] = &["NAME", "BEZEICHNUNG"];
const SYNOPSIS_SECTIONS: &[&str] = &["SYNOPSIS", "ÜBERSICHT"];
const EXAMPLE_SECTIONS: &[&str] = &["EXAMPLES", "EXAMPLE", "BEISPIELE", "BEISPIEL"];
const NO_OPTION_SECTIONS: &[&str] = &[
    "SEE ALSO",
    "SIEHE AUCH",
    "AUTHOR",
    "AUTHORS",
    "AUTOR",
    "AUTOREN",
    "BUGS",
    "FEHLER",
    "REPORTING BUGS",
    "FEHLER MELDEN",
    "COPYRIGHT",
    "HISTORY",
    "GESCHICHTE",
    "ÜBERSETZUNG",
];
const SOFT_HYPHEN: char = '\u{2010}';
const PROMPTS: &[&str] = &["$ ", "# ", "% "];

pub struct ManOption {
    pub flags: String,
    pub description: String,
}

pub struct ManExample {
    pub line: String,
    pub description: String,
}

pub struct ManPage {
    pub summary: String,
    pub synopsis: Vec<String>,
    pub options: Vec<ManOption>,
    pub examples: Vec<ManExample>,
}

struct Line {
    indent: usize,
    text: String,
}

enum Block {
    Prose { text: String, bullet: bool },
    Commands(Vec<String>),
}

struct Section {
    title: String,
    lines: Vec<Option<Line>>,
}

pub struct ManParser;

impl ManParser {
    /// Cleans the rendered page, splits it into sections at unindented capital lines and extracts
    /// summary, synopsis, options and examples of the command `name`.
    pub fn parse(name: &str, raw: &str) -> ManPage {
        let sections = Self::sections(&Self::clean(raw));
        let mut page = ManPage {
            summary: String::new(),
            synopsis: Vec::new(),
            options: Vec::new(),
            examples: Vec::new(),
        };
        for section in &sections {
            match section.title.as_str() {
                title if NAME_SECTIONS.contains(&title) => page.summary = Self::summary(section),
                title if SYNOPSIS_SECTIONS.contains(&title) => {
                    page.synopsis = Self::synopsis(name, section)
                }
                title if EXAMPLE_SECTIONS.contains(&title) => {
                    page.examples.extend(Self::examples(name, section))
                }
                title if !NO_OPTION_SECTIONS.contains(&title) => {
                    page.options.extend(Self::options(section))
                }
                _ => {}
            }
        }
        page
    }

    /// Removes ANSI escape sequences and backspace overstrike (`X\bY` keeps `Y`), expands tabs
    /// to the next multiple of 8 and drops every other control character except newline.
    fn clean(raw: &str) -> String {
        let mut out: Vec<char> = Vec::with_capacity(raw.len());
        let mut chars = raw.chars().peekable();
        let mut column: usize = 0;
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => {
                    if chars.peek() == Some(&'[') {
                        chars.next();
                        for next in chars.by_ref() {
                            if ('\x40'..='\x7e').contains(&next) {
                                break;
                            }
                        }
                    } else {
                        chars.next();
                    }
                }
                '\x08' => {
                    if out.last().is_some_and(|last| *last != '\n') {
                        out.pop();
                        column = column.saturating_sub(1);
                    }
                }
                '\n' => {
                    out.push('\n');
                    column = 0;
                }
                '\t' => {
                    let spaces = 8 - column % 8;
                    out.extend(std::iter::repeat_n(' ', spaces));
                    column += spaces;
                }
                c if c.is_control() => {}
                c => {
                    out.push(c);
                    column += 1;
                }
            }
        }
        out.into_iter().collect()
    }

    /// Splits the text at section headers. Lines without indentation that are no header (page
    /// header, footer) and everything before the first header are dropped. Blank lines are kept
    /// as `None`.
    fn sections(text: &str) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        for raw in text.lines() {
            let trimmed = raw.trim_end();
            if trimmed.is_empty() {
                if let Some(section) = sections.last_mut() {
                    section.lines.push(None);
                }
                continue;
            }
            let indent = trimmed.len() - trimmed.trim_start().len();
            if indent == 0 {
                if Self::is_header(trimmed) {
                    sections.push(Section {
                        title: trimmed.to_string(),
                        lines: Vec::new(),
                    });
                }
                continue;
            }
            if let Some(section) = sections.last_mut() {
                section.lines.push(Some(Line {
                    indent,
                    text: trimmed.trim_start().to_string(),
                }));
            }
        }
        sections
    }

    /// True for lines made of capitals (umlauts included), digits and spaces with at least one
    /// capital.
    fn is_header(line: &str) -> bool {
        line.chars().any(char::is_uppercase)
            && line
            .chars()
            .all(|c| c.is_uppercase() || c.is_ascii_digit() || c == ' ')
    }

    /// Joins the NAME section and returns the text after the first ` - `, or the whole text when
    /// there is none.
    fn summary(section: &Section) -> String {
        let text = Self::join(
            section
                .lines
                .iter()
                .flatten()
                .map(|line| line.text.as_str()),
        );
        match text.split_once(" - ") {
            Some((_, summary)) => summary.trim().to_string(),
            None => text,
        }
    }

    /// Returns one joined line per paragraph of the SYNOPSIS section. Lines indented less than
    /// the shallowest line starting with the command name are subheadings (`Aufruf im
    /// UNIX-Stil`) and are dropped.
    fn synopsis(name: &str, section: &Section) -> Vec<String> {
        let starts = |text: &str| {
            text.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        };
        let command_indent = section
            .lines
            .iter()
            .flatten()
            .filter(|line| starts(&line.text))
            .map(|line| line.indent)
            .min()
            .unwrap_or(0);
        Self::paragraphs(section)
            .into_iter()
            .map(|lines| {
                Self::join(
                    lines
                        .iter()
                        .filter(|line| line.indent >= command_indent)
                        .map(|line| line.text.as_str()),
                )
            })
            .filter(|line| !line.is_empty())
            .collect()
    }

    /// Collects the options of a section. A line starting with `-` or `[-` that is not inside a
    /// running description opens an option; the tag ends at the first double space, the rest
    /// starts the description. Lines indented deeper than the tag and blank lines continue the
    /// description, any other line ends it. Options without description are dropped.
    fn options(section: &Section) -> Vec<ManOption> {
        let mut options = Vec::new();
        let mut current: Option<(usize, String, Vec<String>)> = None;
        for line in &section.lines {
            let Some(line) = line else {
                continue;
            };
            if let Some((indent, _, description)) = current.as_mut()
                && line.indent > *indent
            {
                description.push(line.text.clone());
                continue;
            }
            if let Some(option) = current.take() {
                options.push(option);
            }
            if Self::is_tag(&line.text) {
                let (tag, rest) = match line.text.split_once("  ") {
                    Some((tag, rest)) => (tag, rest.trim()),
                    None => (line.text.as_str(), ""),
                };
                let tag = tag
                    .trim()
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .to_string();
                let description = if rest.is_empty() {
                    Vec::new()
                } else {
                    vec![rest.to_string()]
                };
                current = Some((line.indent, tag, description));
            }
        }
        options.extend(current);
        options
            .into_iter()
            .map(|(_, flags, description)| ManOption {
                flags,
                description: Self::join(description.iter().map(String::as_str)),
            })
            .filter(|option| !option.description.is_empty())
            .collect()
    }

    /// True when the text starts with `-` or `[-` followed by a letter, digit, `-` or `?`.
    fn is_tag(text: &str) -> bool {
        let rest = text.strip_prefix("[-").or_else(|| text.strip_prefix('-'));
        rest.and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '?')
    }

    /// Collects the command lines of an EXAMPLES section. A line is a command line when it starts
    /// with the command name and is indented deeper than the shallowest line of the section or
    /// the section has only one indent, or when it carries a prompt and contains the command name
    /// as a word. A trailing `\` joins the next line. Lines that are only `or` are skipped, a line
    /// starting with `•` opens a new prose block. Command lines in a row, also across blank lines,
    /// form one group. When the prose block after the group starts lowercase, it continues the
    /// sentence of the block before it and the description is both joined. Otherwise it is the
    /// block before when that ends with `:` or is a bullet, otherwise the block after, otherwise
    /// the one before. A leading parenthesized note is removed from the description.
    fn examples(name: &str, section: &Section) -> Vec<ManExample> {
        let lines: Vec<&Line> = section.lines.iter().flatten().collect();
        let shallowest = lines.iter().map(|line| line.indent).min().unwrap_or(0);
        let uniform = lines.iter().all(|line| line.indent == shallowest);

        let mut blocks: Vec<Block> = Vec::new();
        for paragraph in Self::paragraphs(section) {
            let mut prose: Vec<&str> = Vec::new();
            let mut bullet = false;
            let mut rows = paragraph.iter();
            while let Some(line) = rows.next() {
                if line.text == "or" {
                    continue;
                }
                let command = Self::command_line(name, &line.text)
                    .filter(|(_, prompt)| *prompt || uniform || line.indent > shallowest);
                let Some((text, _)) = command else {
                    if let Some(rest) = line.text.strip_prefix('•') {
                        Self::flush(&mut blocks, &mut prose, bullet);
                        bullet = true;
                        prose.push(rest);
                    } else {
                        prose.push(&line.text);
                    }
                    continue;
                };
                Self::flush(&mut blocks, &mut prose, bullet);
                bullet = false;
                let mut text = text.to_string();
                while text.ends_with('\\') {
                    text.pop();
                    match rows.next() {
                        Some(next) => text = format!("{} {}", text.trim_end(), next.text),
                        None => break,
                    }
                }
                let text = Self::squeeze(&text);
                match blocks.last_mut() {
                    Some(Block::Commands(commands)) => commands.push(text),
                    _ => blocks.push(Block::Commands(vec![text])),
                }
            }
            Self::flush(&mut blocks, &mut prose, bullet);
        }

        let mut examples = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            let Block::Commands(commands) = block else {
                continue;
            };
            let before = index.checked_sub(1).and_then(|i| blocks.get(i));
            let after = blocks.get(index + 1);
            let continuation = match after {
                Some(Block::Prose {
                         text,
                         bullet: false,
                     }) if text.chars().next().is_some_and(char::is_lowercase) => Some(text.as_str()),
                _ => None,
            };
            let description = match (before, after) {
                (
                    Some(Block::Prose {
                             text,
                             bullet: false,
                         }),
                    _,
                ) if continuation.is_some() => {
                    format!(
                        "{} {}",
                        text.trim_end_matches(':').trim_end(),
                        continuation.unwrap_or_default()
                    )
                }
                (Some(Block::Prose { text, bullet }), _) if *bullet || text.ends_with(':') => {
                    text.trim_end_matches(':').trim_end().to_string()
                }
                (_, Some(Block::Prose { text, .. })) | (Some(Block::Prose { text, .. }), _) => {
                    text.clone()
                }
                _ => String::new(),
            };
            let description = Self::strip_note(&description);
            for line in commands {
                examples.push(ManExample {
                    line: line.clone(),
                    description: description.clone(),
                });
            }
        }
        examples
    }

    /// Joins the collected prose lines into a block and clears them.
    fn flush(blocks: &mut Vec<Block>, prose: &mut Vec<&str>, bullet: bool) {
        if !prose.is_empty() {
            blocks.push(Block::Prose {
                text: Self::join(prose.drain(..)),
                bullet,
            });
        }
    }

    /// Removes a leading `(...)` note and a following `.` when text remains after it.
    fn strip_note(text: &str) -> String {
        if let Some(rest) = text.strip_prefix('(')
            && let Some(end) = rest.find(')')
        {
            let remainder = rest[end + 1..].trim_start_matches('.').trim();
            if !remainder.is_empty() {
                return remainder.to_string();
            }
        }
        text.to_string()
    }

    /// Strips an optional prompt and returns the text with a flag for the prompt. Without prompt
    /// the text must start with the command name followed by a space or the end of the line, with
    /// prompt the name must appear as a word anywhere.
    fn command_line<'a>(name: &str, text: &'a str) -> Option<(&'a str, bool)> {
        if let Some(rest) = PROMPTS.iter().find_map(|prompt| text.strip_prefix(prompt)) {
            return rest
                .split_whitespace()
                .any(|word| word == name)
                .then_some((rest, true));
        }
        let rest = text.strip_prefix(name)?;
        (rest.is_empty() || rest.starts_with(' ')).then_some((text, false))
    }

    /// Groups the non blank lines of a section into paragraphs separated by blank lines.
    fn paragraphs(section: &Section) -> Vec<Vec<&Line>> {
        let mut paragraphs: Vec<Vec<&Line>> = vec![Vec::new()];
        for line in &section.lines {
            match line {
                Some(line) => paragraphs.last_mut().expect("never empty").push(line),
                None => paragraphs.push(Vec::new()),
            }
        }
        paragraphs.retain(|paragraph| !paragraph.is_empty());
        paragraphs
    }

    /// Joins lines with one space, a line ending in U+2010 directly with the next one, and
    /// collapses runs of spaces.
    fn join<'a>(lines: impl Iterator<Item = &'a str>) -> String {
        let mut text = String::new();
        for line in lines {
            if text.ends_with(SOFT_HYPHEN) {
                text.pop();
            } else if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(line.trim());
        }
        Self::squeeze(&text)
    }

    /// Collapses runs of spaces into one and trims both ends.
    fn squeeze(text: &str) -> String {
        text.split(' ')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNZIP: &str = r#"UNZIP(1L)                                                                                                                                                                                     UNZIP(1L)

NAME
     unzip - list, test and extract compressed files in a ZIP archive

SYNOPSIS
     unzip [-Z] [-cflptTuvz[abjnoqsCDKLMUVWX$/:^]] file[.zip] [file(s) ...]  [-x xfile(s) ...] [-d exdir]

DESCRIPTION
     unzip will list, test, or extract files from a ZIP archive, commonly found on MS-DOS systems.  The default behavior (with no options) is to extract into the current directory (and subdirectories
     below  it) all files from the specified ZIP archive.  A companion program, zip(1L), creates ZIP archives; both programs are compatible with archives created by PKWARE's PKZIP and PKUNZIP for MS-
     DOS, but in many cases the program options or default behaviors differ.

ARGUMENTS
     file[.zip]
            Path of the ZIP archive(s).  If the file specification is a wildcard, each matching file is processed in an order determined by the operating system (or file system).  Only  the  filename
            can be a wildcard; the path itself cannot.  Wildcard expressions are similar to those supported in commonly used Unix shells (sh, ksh, csh) and may contain:

            *      matches a sequence of 0 or more characters

            ?      matches exactly 1 character

            [...]  matches  any  single character found inside the brackets; ranges are specified by a beginning character, a hyphen, and an ending character.  If an exclamation point or a caret (`!'
                   or `^') follows the left bracket, then the range of characters within the brackets is complemented (that is, anything except the characters inside  the  brackets  is  considered  a
                   match).  To specify a verbatim left bracket, the three-character sequence ``[[]'' has to be used.

            (Be  sure  to quote any character that might otherwise be interpreted or modified by the operating system, particularly under Unix and VMS.)  If no matches are found, the specification is
            assumed to be a literal filename; and if that also fails, the suffix .zip is appended.  Note that self-extracting ZIP files are supported, as with any other ZIP archive; just specify  the
            .exe suffix (if any) explicitly.

     [file(s)]
            An  optional  list  of archive members to be processed, separated by spaces.  (VMS versions compiled with VMSCLI defined must delimit files with commas instead.  See -v in OPTIONS below.)
            Regular expressions (wildcards) may be used to match multiple members; see above.  Again, be sure to quote expressions that would otherwise be expanded or modified by the  operating  sys‐
            tem.

     [-x xfile(s)]
            An  optional  list  of archive members to be excluded from processing.  Since wildcard characters normally match (`/') directory separators (for exceptions see the option -W), this option
            may be used to exclude any files that are in subdirectories.  For example, ``unzip foo *.[ch] -x */*'' would extract all C source files in the main directory, but none in any  subdirecto‐
            ries.  Without the -x option, all C source files in all directories within the zipfile would be extracted.

     [-d exdir]
            An  optional  directory to which to extract files.  By default, all files and subdirectories are recreated in the current directory; the -d option allows extraction in an arbitrary direc‐
            tory (always assuming one has permission to write to the directory).  This option need not appear at the end of the command line; it is also  accepted  before  the  zipfile  specification
            (with the normal options), immediately after the zipfile specification, or between the file(s) and the -x option.  The option and directory may be concatenated without any white space be‐
            tween  them, but note that this may cause normal shell behavior to be suppressed.  In particular, ``-d ~'' (tilde) is expanded by Unix C shells into the name of the user's home directory,
            but ``-d~'' is treated as a literal subdirectory ``~'' of the current directory.

OPTIONS
     Note that, in order to support obsolescent hardware, unzip's usage screen is limited to 22 or 23 lines and should therefore be considered only a reminder of the basic unzip syntax rather than an
     exhaustive list of all possible flags.  The exhaustive list follows:

     -Z     zipinfo(1L) mode.  If the first option on the command line is -Z, the remaining options are taken to be zipinfo(1L) options.  See the appropriate manual page for a  description  of  these
            options.

     -A     [OS/2, Unix DLL] print extended help for the DLL's programming interface (API).

     -c     extract  files  to  stdout/screen (``CRT'').  This option is similar to the -p option except that the name of each file is printed as it is extracted, the -a option is allowed, and ASCII-
            EBCDIC conversion is automatically performed if appropriate.  This option is not listed in the unzip usage screen.

     -f     freshen existing files, i.e., extract only those files that already exist on disk and that are newer than the disk copies.  By default unzip queries before overwriting, but the -o  option
            may  be  used to suppress the queries.  Note that under many operating systems, the TZ (timezone) environment variable must be set correctly in order for -f and -u to work properly (under
            Unix the variable is usually set automatically).  The reasons for this are somewhat subtle but have to do with the differences between DOS-format file times (always local time) and  Unix-
            format  times (always in GMT/UTC) and the necessity to compare the two.  A typical TZ value is ``PST8PDT'' (US Pacific time with automatic adjustment for Daylight Savings Time or ``summer
            time'').

     -l     list archive files (short format).  The names, uncompressed file sizes and modification dates and times of the specified files are printed, along with totals for all files specified.   If
            UnZip  was  compiled  with OS2_EAS defined, the -l option also lists columns for the sizes of stored OS/2 extended attributes (EAs) and OS/2 access control lists (ACLs).  In addition, the
            zipfile comment and individual file comments (if any) are displayed.  If a file was archived from a single-case file system (for example, the old MS-DOS FAT file system) and the -L option
            was given, the filename is converted to lowercase and is prefixed with a caret (^).

     -p     extract files to pipe (stdout).  Nothing but the file data is sent to stdout, and the files are always extracted in binary format, just as they are stored (no conversions).


"#;

    #[test]
    fn reads_summary_and_synopsis() {
        let page = ManParser::parse("unzip", UNZIP);
        assert_eq!(
            page.summary,
            "list, test and extract compressed files in a ZIP archive"
        );
        assert_eq!(page.synopsis.len(), 1);
        assert!(page.synopsis[0].starts_with("unzip [-Z]"));
        assert!(page.synopsis[0].ends_with("[-d exdir]"));
    }

    #[test]
    fn reads_options_from_arguments_and_options() {
        let page = ManParser::parse("unzip", UNZIP);
        let flags: Vec<&str> = page
            .options
            .iter()
            .map(|option| option.flags.as_str())
            .collect();
        assert_eq!(
            flags,
            [
                "-x xfile(s)",
                "-d exdir",
                "-Z",
                "-A",
                "-c",
                "-f",
                "-l",
                "-p"
            ]
        );
        let exdir = &page.options[1];
        assert!(
            exdir
                .description
                .starts_with("An optional directory to which to extract files.")
        );
        assert!(exdir.description.contains("arbitrary directory"));
        assert!(exdir.description.contains("white space between them"));
        assert!(!exdir.description.contains("  "));
        let zipinfo = &page.options[2];
        assert_eq!(
            zipinfo.description,
            "zipinfo(1L) mode. If the first option on the command line is -Z, the remaining options \
             are taken to be zipinfo(1L) options. See the appropriate manual page for a description \
             of these options."
        );
    }

    #[test]
    fn ignores_page_header_and_wildcard_list() {
        let page = ManParser::parse("unzip", UNZIP);
        assert!(
            page.options
                .iter()
                .all(|option| !option.flags.contains("UNZIP"))
        );
        assert!(
            page.options
                .iter()
                .all(|option| !option.flags.starts_with('*'))
        );
        assert!(page.examples.is_empty());
    }

    const TAR_DE: &str = r#"TAR(1)                                                                                    Handbuch zu GNU TAR                                                                                    TAR(1)

BEZEICHNUNG
     tar - ein Archivierungswerkzeug

ÜBERSICHT
   Traditioneller Aufruf
     tar {A|c|d|r|t|u|x}[GnSkUWOmpsMBiajJzZhPlRvwo] [ARG …]

   Aufruf im UNIX-Stil
     tar -A [OPTIONEN] -f ARCHIV ARCHIV …

     tar -c [-f ARCHIV] [OPTIONEN] [DATEI …]

ANMERKUNGEN
     Diese Handbuchseite ist eine Kurzbeschreibung von GNU tar. Detailliertere Erläuterungen einschließlich Beispielen und Empfehlungen für Befehlsaufrufe finden Sie im GNU Tar Manual im
     Texinfo-Format. Wenn das Anzeigeprogramm info(1) und die Dokumentation zu Tar auf Ihrem System korrekt installiert sind, können Sie mit dem Befehl

         info tar

     auf das vollständige Handbuch zugreifen.

BESCHREIBUNG
     GNU tar ist ein Archivprogramm, das mit dem Ziel entwickelt wird, mehrere Dateien in einer einzigen Datei zu speichern (einem Archiv) sowie diese Dateien zu bearbeiten. Das Archiv kann entweder
     eine reguläre Datei oder ein Gerät sein (zum Beispiel ein Bandlaufwerk, woraus der Name des Programms abgeleitet wurde, der für tape archiver steht), das sich auf einem lokalen Rechner oder auch
"#;

    #[test]
    fn reads_german_pages() {
        let page = ManParser::parse("tar", TAR_DE);
        assert_eq!(page.summary, "ein Archivierungswerkzeug");
        assert_eq!(
            page.synopsis,
            [
                "tar {A|c|d|r|t|u|x}[GnSkUWOmpsMBiajJzZhPlRvwo] [ARG …]",
                "tar -A [OPTIONEN] -f ARCHIV ARCHIV …",
                "tar -c [-f ARCHIV] [OPTIONEN] [DATEI …]",
            ]
        );
        assert!(page.options.is_empty() && page.examples.is_empty());
    }

    #[test]
    fn strips_overstrike_and_ansi() {
        let raw = "N\x08NA\x08AM\x08ME\x08E\n     \x1b[1mls\x1b[0m - list directory contents\n";
        let page = ManParser::parse("ls", raw);
        assert_eq!(page.summary, "list directory contents");
    }

    #[test]
    fn expands_tabs_and_drops_controls() {
        assert_eq!(ManParser::clean("a\tb\x07c"), "a       bc");
    }

    const UNZIP_EXAMPLES: &str = r#"EXAMPLES
     To use unzip to extract all members of the archive letters.zip into the current directory and subdirectories below it, creating any subdirectories as necessary:

     unzip letters

     To extract all members of letters.zip into the current directory only:

     unzip -j letters

     To test letters.zip, printing only a summary message indicating whether the archive is OK or not:

     unzip -tq letters

     To test all zipfiles in the current directory, printing only the summaries:

     unzip -tq \*.zip

     (The backslash before the asterisk is only required if the shell expands wildcards, as in Unix; double quotes could have been used instead, as in the source examples below.)  To extract to
     standard output all members of letters.zip whose names end in .tex, auto-converting to the local end-of-line convention and piping the output into more(1):

     unzip -ca letters \*.tex | more

     To extract the binary file paper1.dvi to standard output and pipe it to a printing program:

     unzip -p articles paper1.dvi | dvips

     To extract all FORTRAN and C source files--*.f, *.c, *.h, and Makefile--into the /tmp directory:

     unzip source.zip "*.[fch]" Makefile -d /tmp

     (the double quotes are necessary only in Unix and only if globbing is turned on).  To extract all FORTRAN and C source files, regardless of case (e.g., both *.c and *.C, and any makefile,
     Makefile, MAKEFILE or similar):

     unzip -C source.zip "*.[fch]" makefile -d /tmp

     To extract any such files but convert any uppercase MS-DOS or VMS names to lowercase and convert the line-endings of all of the files to the local standard (without respect to any files that
     might be marked ``binary''):

     unzip -aaCL source.zip "*.[fch]" makefile -d /tmp

     To extract only newer versions of the files already in the current directory, without querying (NOTE:  be careful of unzipping in one timezone a zipfile created in another--ZIP archives other
     than those created by Zip 2.1 or later contain no timezone information, and a ``newer'' file from an eastern timezone may, in fact, be older):

     unzip -fo sources

     To extract newer versions of the files already in the current directory and to create any files not already there (same caveat as previous example):

     unzip -uo sources

     To display a diagnostic screen showing which unzip and zipinfo options are stored in environment variables, whether decryption support was compiled in, the compiler with which unzip was
     compiled, etc.:

     unzip -v

     In the last five examples, assume that UNZIP or UNZIP_OPTS is set to -q.  To do a singly quiet listing:

     unzip -l file.zip

     To do a doubly quiet listing:

     unzip -ql file.zip

     (Note that the ``.zip'' is generally not necessary.)  To do a standard listing:

     unzip --ql file.zip
     or
     unzip -l-q file.zip
     or
     unzip -l--q file.zip
     (Extra minuses in options don't hurt.)

TIPS
"#;

    const FIND_EXAMPLES: &str = r#"EXAMPLES
   Simple `find|xargs` approach
     •   Find files named core in or below the directory /tmp and delete them.

             $ find /tmp -name core -type f -print | xargs /bin/rm -f

         Note that this will work incorrectly if there are any filenames containing newlines, single or double quotes, or spaces.

   Safer `find -print0 | xargs -0` approach
     •   Find files named core in or below the directory /tmp and delete them, processing filenames in such a way that file or directory names containing single or double quotes, spaces or newlines
         are correctly handled.

             $ find /tmp -name core -type f -print0 | xargs -0 /bin/rm -f

         The -name test comes before the -type test in order to avoid having to call stat(2) on every file.

     Note that there is still a race between the time find traverses the hierarchy printing the matching filenames, and the time the process executed by xargs works with that file.

   Processing arbitrary starting points
     •   Given that another program proggy pre-filters and creates a huge NUL-separated list of files, process those as starting points, and find all regular, empty files among them:

             $ proggy | find -files0-from - -maxdepth 0 -type f -empty

         The use of `-files0-from -' means to read the names of the starting points from standard input, i.e., from the pipe; and -maxdepth 0 ensures that only explicitly those entries are examined
         without recursing into directories (in the case one of the starting points is one).

   Executing a command for each file
     •   Run file on every file in or below the current directory.

             $ find . -type f -exec file '{}' \;

         Notice that the braces are enclosed in single quote marks to protect them from interpretation as shell script punctuation.  The semicolon is similarly protected by the use of a backslash,
         though single quotes could have been used in that case also.

     In many cases, one might prefer the `-exec ... +' or better the `-execdir ... +' syntax for performance and security reasons.

   Traversing the filesystem just once —— for 2 different actions
     •   Traverse the filesystem just once, listing set-user-ID files and directories into /root/suid.txt and large files into /root/big.txt.

             $ find / \
                 \( -perm -4000 -fprintf /root/suid.txt '%#m %u %p\n' \) , \
                 \( -size +100M -fprintf /root/big.txt '%-10s %p\n' \)

         This example uses the line-continuation character '\' on the first two lines to instruct the shell to continue reading the command on the next line.

   Searching files by age
     •   Search for files in your home directory which have been modified in the last twenty-four hours.

             $ find $HOME -mtime 0

         This command works this way because the time since each file was last modified is divided by 24 hours and any remainder is discarded.  That means that to match -mtime 0, a file will have to
         have a modification in the past which is less than 24 hours ago.

   Searching files by permissions
     •   Search for files which are executable but not readable.

             $ find /sbin /usr/sbin -executable \! -readable -print

     •   Search for files which are writable by either their owner or their group.

             $ find . -perm /220
             $ find . -perm /u+w,g+w
             $ find . -perm /u=w,g=w
"#;

    const ZIP_EXAMPLES: &str = r#"EXAMPLES
     The simplest example:

            zip stuff *

     creates the archive stuff.zip (assuming it does not exist) and puts all the files in the current directory in it, in compressed form (the .zip suffix is added automatically, unless the archive
     name contains a dot already; this allows the explicit specification of other suffixes).

     Because of the way the shell on Unix does filename substitution, files starting with "." are not included; to include these as well:

            zip stuff .* *

     Even this will not include any subdirectories from the current directory.

     To zip up an entire directory, the command:

            zip -r foo foo

     creates the archive foo.zip, containing all the files and directories in the directory foo that is contained within the current directory.

     You may want to make a zip archive that contains the files in foo, without recording the directory name, foo.  You can use the -j option to leave off the paths, as in:

            zip -j foo foo/*

     If you are short on disk space, you might not have enough room to hold both the original directory and the corresponding compressed zip archive.  In this case, you can create the archive in
     steps using the -m option.  If foo contains the subdirectories tom, dick, and harry, you can:

            zip -rm foo foo/tom
            zip -rm foo foo/dick
            zip -rm foo foo/harry

     where the first command creates foo.zip, and the next two add to it.  At the completion of each zip command, the last created archive is deleted, making room for the next zip command to
     function.

     Use -s to set the split size and create a split archive.  The size is given as a number followed optionally by one of k (kB), m (MB), g (GB), or t (TB).  The command

            zip -s 2g -r split.zip foo

     creates a split archive of the directory foo with splits no bigger than 2 GB each.  If foo contained 5 GB of contents and the contents were stored in the split archive without compression (to
     make this example simple), this would create three splits, split.z01 at 2 GB, split.z02 at 2 GB, and split.zip at a little over 1 GB.

     The -sp option can be used to pause zip between splits to allow changing removable media, for example, but read the descriptions and warnings for both -s and -sp below.

     Though zip does not update split archives, zip provides the new option -O (--output-file) to allow split archives to be updated and saved in a new archive.  For example,

            zip inarchive.zip foo.c bar.c --out outarchive.zip

     reads archive inarchive.zip, even if split, adds the files foo.c and bar.c, and writes the resulting archive to outarchive.zip.  If inarchive.zip is split then outarchive.zip defaults to the
     same split size.  Be aware that outarchive.zip and any split files that are created with it are always overwritten without warning.  This may be changed in the future.

PATTERN MATCHING
"#;

    #[test]
    fn joins_lowercase_continuations_from_zip() {
        let page = ManParser::parse("zip", ZIP_EXAMPLES);
        let pairs = pairs(&page);
        assert_eq!(pairs.len(), 9);
        assert!(
            pairs[0]
                .1
                .starts_with("The simplest example creates the archive stuff.zip")
        );
        assert_eq!(
            pairs[1].1,
            "Because of the way the shell on Unix does filename substitution, files starting with \".\" are not included; to include these as well"
        );
        assert_eq!(pairs[2].0, "zip -r foo foo");
        assert!(pairs[2].1.starts_with("To zip up an entire directory, the command creates the archive foo.zip, containing all the files and directories"));
        assert!(
            pairs[4]
                .1
                .ends_with("making room for the next zip command to function.")
        );
        assert_eq!(pairs[4].1, pairs[6].1);
        assert!(
            pairs[7]
                .1
                .contains("The command creates a split archive of the directory foo")
        );
        assert!(
            pairs[8]
                .1
                .contains("For example, reads archive inarchive.zip")
        );
    }

    fn pairs(page: &ManPage) -> Vec<(&str, &str)> {
        page.examples
            .iter()
            .map(|example| (example.line.as_str(), example.description.as_str()))
            .collect()
    }

    #[test]
    fn reads_unzip_examples_with_description_before() {
        let page = ManParser::parse("unzip", UNZIP_EXAMPLES);
        let pairs = pairs(&page);
        assert_eq!(pairs.len(), 17);
        assert_eq!(
            pairs[1],
            (
                "unzip -j letters",
                "To extract all members of letters.zip into the current directory only"
            )
        );
        assert_eq!(pairs[3].0, r"unzip -tq \*.zip");
        assert!(
            pairs[4]
                .1
                .starts_with("To extract to standard output all members of letters.zip")
        );
        assert!(
            pairs[7]
                .1
                .starts_with("To extract all FORTRAN and C source files, regardless of case")
        );
        assert_eq!(
            pairs[7].0,
            r#"unzip -C source.zip "*.[fch]" makefile -d /tmp"#
        );
        assert_eq!(
            &pairs[14..],
            [
                ("unzip --ql file.zip", "To do a standard listing"),
                ("unzip -l-q file.zip", "To do a standard listing"),
                ("unzip -l--q file.zip", "To do a standard listing"),
            ]
        );
    }

    #[test]
    fn reads_find_examples_with_bullets_prompts_and_continuations() {
        let page = ManParser::parse("find", FIND_EXAMPLES);
        let pairs = pairs(&page);
        assert_eq!(pairs.len(), 10);
        assert_eq!(
            pairs[0],
            (
                "find /tmp -name core -type f -print | xargs /bin/rm -f",
                "Find files named core in or below the directory /tmp and delete them."
            )
        );
        assert_eq!(
            pairs[2].0,
            "proggy | find -files0-from - -maxdepth 0 -type f -empty"
        );
        assert!(
            pairs[2]
                .1
                .ends_with("find all regular, empty files among them")
        );
        assert_eq!(
            pairs[4].0,
            r"find / \( -perm -4000 -fprintf /root/suid.txt '%#m %u %p\n' \) , \( -size +100M -fprintf /root/big.txt '%-10s %p\n' \)"
        );
        assert_eq!(
            pairs[5],
            (
                "find $HOME -mtime 0",
                "Search for files in your home directory which have been modified in the last twenty-four hours."
            )
        );
        assert_eq!(
            &pairs[7..].iter().map(|pair| pair.1).collect::<Vec<_>>(),
            &["Search for files which are writable by either their owner or their group."; 3]
        );
    }

    #[test]
    fn prose_starting_with_the_name_is_no_command() {
        let raw = "EXAMPLES
     unzip extracts into the current directory by default:

          unzip letters
";
        let page = ManParser::parse("unzip", raw);
        assert_eq!(page.examples.len(), 1);
        assert_eq!(page.examples[0].line, "unzip letters");
    }
}