//! The structure of a document: blocks, line by line. What is within the lines comes afterwards, when all
//! link definitions are known.

use super::inline;
use super::links::{Definitions, Links};
use super::scanner::{is_space, Scanner};
use super::tree::{Kind, Tree};
use crate::budget::{look, look_for};

/// From here on, an indented line is code.
const CODE_INDENT: usize = 4;

/// What an open block remembers while its lines come in.
enum Block {
    Document,
    Quote,
    List,
    /// How far content is indented.
    Item(usize),
    Paragraph(Definitions),
    /// A heading with its content, or a line. Nothing follows in it.
    Single(Vec<String>),
    Fence { mark: char, length: usize, indent: usize, lines: Vec<String> },
    IndentedCode(Vec<String>),
    /// The kind by the numbers of the specification, and whether the end was seen.
    Html { kind: u8, is_finished: bool, lines: Vec<String> },
    /// Whether a line without bars still belongs to it.
    Table { rows: Vec<String>, is_lazy: bool },
}

impl Block {
    fn is_container(&self) -> bool {
        matches!(self, Block::Document | Block::Quote | Block::List | Block::Item(_))
    }

    fn can_contain(&self, kind: &Kind) -> bool {
        match self {
            Block::List => matches!(kind, Kind::Item),
            block => block.is_container(),
        }
    }

    /// Whether a line that lacks the marks of the containers can go on with this.
    fn is_lazy(&self) -> bool {
        matches!(self, Block::Paragraph(_) | Block::Table { is_lazy: true, .. })
    }
}

/// Where a line goes on, by character or by column.
#[derive(Clone, Copy)]
enum At {
    Index(usize),
    Column(usize),
}

enum Next {
    /// The line does not belong to the block.
    Not,
    /// The line ends the block.
    End,
    From(At),
}

struct Start {
    blocks: Vec<(Kind, Block)>,
    at: At,
    /// The paragraph so far becomes part of the new block.
    replaces: bool,
}

struct Parser {
    tree: Tree,
    open: Vec<(usize, Block)>,
    links: Links,
    /// Blocks with lines whose content is to be read at the end.
    content: Vec<(usize, String)>,
    line: Vec<char>,
    /// Where we are in the line. Columns count tabs, up to the next multiple of four.
    index: usize,
    column: usize,
    /// The place is within a tab.
    in_tab: bool,
    /// The next character that is no space.
    next: usize,
    next_column: usize,
    is_blank: bool,
    /// From here on the line has only one character, apart from spaces.
    same_from: usize,
}

pub fn parse(source: &str) -> Tree {
    let mut p = Parser {
        tree: Tree::new(),
        open: vec![(Tree::ROOT, Block::Document)],
        links: Links::default(),
        content: Vec::new(),
        line: Vec::new(),
        index: 0,
        column: 0,
        in_tab: false,
        next: 0,
        next_column: 0,
        is_blank: true,
        same_from: 0,
    };
    let source = source.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "\u{fffd}");
    source.strip_suffix('\n').unwrap_or(&source).split('\n').for_each(|l| p.line(l));
    p.close(p.open.len());
    for (node, text) in &p.content {
        inline::parse(&mut p.tree, *node, text, &p.links);
    }
    p.tree.merge_texts();
    p.tree
}

fn to_tab_stop(column: usize) -> usize {
    4 - column % 4
}

pub fn is_space_or_tab(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

fn text_of(line: &[char]) -> String {
    line.iter().collect()
}

impl Parser {
    fn line(&mut self, line: &str) {
        look_for(line.len());
        self.line = line.chars().collect();
        (self.index, self.column, self.in_tab) = (0, 0, false);
        (self.next, self.next_column) = (0, 0);
        self.same_from = same_from(&self.line);
        let mut matched = 1;
        while matched < self.open.len() {
            look();
            self.find_next();
            match self.goes_on(matched) {
                Next::Not => break,
                Next::End => return self.close(self.open.len() - matched),
                Next::From(at) => self.move_to(at),
            }
            matched += 1;
        }
        let mut unmatched = self.open.len() - matched;
        let mut within = matched - 1;
        let mut has_started = false;
        while matches!(self.open[within].1, Block::Paragraph(_)) || self.open[within].1.is_container() {
            self.find_next();
            look();
            let start = if self.is_blank { None } else { self.start(within) };
            let Some(start) = start else {
                self.move_to(At::Index(self.next));
                break;
            };
            has_started = true;
            self.close(std::mem::take(&mut unmatched));
            self.move_to(start.at);
            if start.replaces {
                self.replace_paragraph();
            }
            for (kind, block) in start.blocks {
                self.add(kind, block);
            }
            within = self.open.len() - 1;
        }
        let is_lazy = self.open.last().is_some_and(|b| b.1.is_lazy());
        if !has_started && !self.is_blank && is_lazy {
            return self.add_line();
        }
        self.close(unmatched);
        if !self.open[within].1.is_container() {
            self.add_line();
        } else if !self.is_blank {
            self.add(Kind::Paragraph, Block::Paragraph(Definitions::default()));
            self.add_line();
        }
    }

    /// What it has found stays as long as we are in the spaces before it.
    fn find_next(&mut self) {
        if self.index > self.next {
            (self.next, self.next_column) = (self.index, self.column);
        }
        while let Some(c) = self.line.get(self.next).filter(|c| is_space_or_tab(**c)) {
            self.next_column += if *c == '\t' { to_tab_stop(self.next_column) } else { 1 };
            self.next += 1;
        }
        self.is_blank = self.next == self.line.len();
    }

    fn indent(&self) -> usize {
        self.next_column - self.column
    }

    fn advance(&mut self) {
        self.column += if self.line[self.index] == '\t' { to_tab_stop(self.column) } else { 1 };
        self.index += 1;
    }

    fn move_to(&mut self, at: At) {
        let is_beyond = match at {
            At::Index(i) => i >= self.next,
            At::Column(c) => c >= self.next_column,
        };
        if is_beyond {
            (self.index, self.column) = (self.next, self.next_column);
        }
        self.in_tab = false;
        match at {
            At::Index(i) => {
                while self.index < i && self.index < self.line.len() {
                    self.advance();
                }
            }
            At::Column(c) => {
                while self.column < c && self.index < self.line.len() {
                    self.advance();
                }
                if self.column > c {
                    self.index -= 1;
                    self.column = c;
                    self.in_tab = true;
                }
            }
        }
    }

    /// The line from where we are. What is left of a tab counts as spaces.
    fn rest(&self) -> String {
        if !self.in_tab {
            return text_of(&self.line[self.index..]);
        }
        " ".repeat(to_tab_stop(self.column)) + &text_of(&self.line[self.index + 1..])
    }

    fn add_line(&mut self) {
        let rest = self.rest();
        match &mut self.open.last_mut().expect("the document is open").1 {
            Block::Paragraph(definitions) => definitions.line(rest),
            Block::Fence { lines, .. } | Block::IndentedCode(lines) | Block::Table { rows: lines, .. } => lines.push(rest),
            Block::Html { kind, is_finished, lines } => {
                *is_finished |= ends_html(*kind, &rest);
                lines.push(rest);
            }
            _ => {}
        }
    }

    fn add(&mut self, kind: Kind, block: Block) {
        while !self.open.last().is_some_and(|b| b.1.can_contain(&kind)) {
            self.close(1);
        }
        let parent = self.open.last().map_or(Tree::ROOT, |b| b.0);
        let node = self.tree.add(kind);
        self.tree.append(parent, node);
        self.open.push((node, block));
    }

    fn close(&mut self, count: usize) {
        for _ in 0..count {
            let Some((node, block)) = self.open.pop() else { return };
            match block {
                Block::Paragraph(definitions) => {
                    let lines = self.end_paragraph(node, definitions);
                    if lines.is_empty() {
                        self.tree.unlink(node);
                    } else {
                        self.content.push((node, lines.join("\n")));
                    }
                }
                Block::Single(lines) if !lines.is_empty() => self.content.push((node, lines.join("\n"))),
                Block::Fence { lines, .. } => {
                    // The first line describes the code.
                    let text = lines.iter().skip(1).map(|l| format!("{l}\n")).collect();
                    *self.tree.kind_mut(node) = Kind::CodeBlock(text);
                }
                Block::IndentedCode(lines) => {
                    let is_empty = |l: &String| l.chars().all(is_space);
                    let end = lines.iter().rposition(|l| !is_empty(l)).map_or(0, |i| i + 1);
                    let text = lines[..end].iter().map(|l| format!("{l}\n")).collect();
                    *self.tree.kind_mut(node) = Kind::CodeBlock(text);
                }
                Block::Html { lines, .. } => *self.tree.kind_mut(node) = Kind::HtmlBlock(lines.join("\n")),
                Block::Table { rows, .. } => self.table(node, &rows),
                _ => {}
            }
        }
    }

    fn replace_paragraph(&mut self) {
        if let Some((node, Block::Paragraph(definitions))) = self.open.pop() {
            self.end_paragraph(node, definitions);
            self.tree.unlink(node);
        }
    }

    /// Takes the definitions out of a paragraph. Gives the lines that are left.
    fn end_paragraph(&mut self, node: usize, definitions: Definitions) -> Vec<String> {
        let (found, lines) = definitions.end();
        for (label, target) in found {
            let definition = self.tree.add(Kind::Definition);
            self.tree.insert_before(node, definition);
            self.links.add(&label, target);
        }
        lines
    }

    fn table(&mut self, table: usize, rows: &[String]) {
        let Some(head) = rows.first() else { return };
        let columns = cells(head).len();
        let node = self.tree.add(Kind::TableHead);
        self.tree.append(table, node);
        self.row(node, head, columns);
        if rows.len() > 2 {
            let body = self.tree.add(Kind::TableBody);
            self.tree.append(table, body);
            // The second row only separates.
            rows[2..].iter().for_each(|r| self.row(body, r, columns));
        }
    }

    fn row(&mut self, parent: usize, line: &str, columns: usize) {
        let row = self.tree.add(Kind::Row);
        self.tree.append(parent, row);
        let cells = cells(line);
        // Whatever a row has, it gets as many cells as the head.
        for i in 0..columns {
            let cell = self.tree.add(Kind::Cell);
            self.tree.append(row, cell);
            let text = cells.get(i).map_or("", |c| c.trim_matches(is_space_or_tab));
            self.content.push((cell, text.to_string()));
        }
    }

    fn goes_on(&mut self, i: usize) -> Next {
        let (is_blank, index, next, indent) = (self.is_blank, self.index, self.next, self.indent());
        let from = |i| Next::From(At::Index(i));
        let is_code = indent >= CODE_INDENT;
        let node = self.open[i].0;
        match &mut self.open[i].1 {
            Block::Document | Block::List => from(index),
            Block::Quote => match self.after_quote() {
                Some(at) => Next::From(at),
                None => Next::Not,
            },
            // An item without content ends with a blank line.
            Block::Item(_) if is_blank && self.tree.first(node).is_none() => Next::Not,
            Block::Item(_) if is_blank => from(next),
            Block::Item(n) if indent >= *n => Next::From(At::Column(self.column + *n)),
            Block::Item(_) | Block::Single(_) => Next::Not,
            Block::Paragraph(_) if is_blank => Next::Not,
            Block::Paragraph(_) => from(index),
            Block::Fence { mark, length, indent, .. } => {
                let rest = &self.line[next..];
                let n = rest.iter().take_while(|c| *c == mark).count();
                if !is_code && n >= *length && rest[n..].iter().all(|c| is_space_or_tab(*c)) {
                    return Next::End;
                }
                let spaces = self.line[index..].iter().take(*indent).take_while(|c| **c == ' ').count();
                from(index + spaces)
            }
            Block::IndentedCode(_) if is_code => Next::From(At::Column(self.column + CODE_INDENT)),
            Block::IndentedCode(_) if is_blank => from(next),
            Block::IndentedCode(_) => Next::Not,
            Block::Html { is_finished, kind, .. } if *is_finished || (is_blank && *kind > 5) => Next::Not,
            Block::Html { .. } => from(index),
            Block::Table { is_lazy, .. } => match self.line[next..].iter().position(|c| *c == '|') {
                None => Next::Not,
                Some(0) if self.line[next + 1..].iter().all(|c| is_space_or_tab(*c)) => {
                    *is_lazy = false;
                    Next::Not
                }
                Some(_) => from(index),
            },
        }
    }

    /// Where the content of a quote goes on, if its mark comes next.
    fn after_quote(&self) -> Option<At> {
        let is_mark = self.indent() < CODE_INDENT && self.line.get(self.next) == Some(&'>');
        let has_space = self.line.get(self.next + 1).is_some_and(|c| is_space_or_tab(*c));
        is_mark.then(|| At::Column(self.next_column + 1 + has_space as usize))
    }

    /// The block that starts here, if one does.
    fn start(&self, within: usize) -> Option<Start> {
        let paragraph: &[String] = match &self.open[within].1 {
            Block::Paragraph(definitions) => &definitions.lines,
            _ => &[],
        };
        let end = At::Index(self.line.len());
        let one = |kind, block, at| Some(Start { blocks: vec![(kind, block)], at, replaces: false });
        if let [head] = paragraph {
            let columns = head.contains('|').then(|| separator(&self.line[self.index..])).flatten();
            if columns.is_some_and(|n| n >= cells(head).len()) {
                let block = Block::Table { rows: vec![head.clone()], is_lazy: true };
                return Some(Start { blocks: vec![(Kind::Table, block)], at: At::Index(self.index), replaces: true });
            }
        }
        let is_code = self.indent() >= CODE_INDENT;
        if is_code {
            let is_paragraph = self.open.last().is_some_and(|b| matches!(b.1, Block::Paragraph(_)));
            let at = At::Column(self.column + CODE_INDENT);
            return if is_paragraph { None } else { one(Kind::CodeBlock(String::new()), Block::IndentedCode(Vec::new()), at) };
        }
        if let Some(at) = self.after_quote() {
            return one(Kind::Quote, Block::Quote, at);
        }
        let line = &self.line[self.next..];
        if let Some(text) = heading(line) {
            let lines = if text.is_empty() { Vec::new() } else { vec![text] };
            return one(Kind::Heading, Block::Single(lines), end);
        }
        if !paragraph.is_empty() && is_underline(line) {
            let block = Block::Single(paragraph.to_vec());
            return Some(Start { blocks: vec![(Kind::Heading, block)], at: end, replaces: true });
        }
        if let Some((mark, length)) = fence(line) {
            let block = Block::Fence { mark, length, indent: self.indent(), lines: Vec::new() };
            return one(Kind::CodeBlock(String::new()), block, At::Index(self.next + length));
        }
        let can_have_tag = !matches!(self.open[within].1, Block::Paragraph(_))
            && !self.open.last().is_some_and(|b| b.1.is_lazy());
        let tag = if line[0] == '<' { html(&text_of(line)) } else { None };
        if let Some(kind) = tag.filter(|k| *k != 7 || can_have_tag) {
            let block = Block::Html { kind, is_finished: false, lines: Vec::new() };
            return one(Kind::HtmlBlock(String::new()), block, At::Index(self.index));
        }
        if self.next >= self.same_from && is_break(line) {
            return one(Kind::Break, Block::Single(Vec::new()), end);
        }
        self.list(line, within, !paragraph.is_empty())
    }

    fn list(&self, line: &[char], within: usize, in_paragraph: bool) -> Option<Start> {
        let (number, mark, length) = marker(line)?;
        let after = self.next_column + length;
        let mut column = after;
        let mut spaces = line[length..].iter().take_while(|c| is_space_or_tab(**c));
        spaces.by_ref().for_each(|c| column += if *c == '\t' { to_tab_stop(column) } else { 1 });
        let has_content = line[length..].iter().any(|c| !is_space_or_tab(*c));
        if in_paragraph && (!has_content || number.is_some_and(|n| n != 1)) {
            return None;
        }
        if !has_content || column - after > CODE_INDENT {
            column = after + 1;
        }
        let item = (Kind::Item, Block::Item(column - self.column));
        let is_same = matches!(self.open[within].1, Block::List)
            && matches!(self.tree.kind(self.open[within].0), Kind::List(n, m) if n.is_some() == number.is_some() && *m == mark);
        let list = (!is_same).then_some((Kind::List(number, mark), Block::List));
        Some(Start { blocks: list.into_iter().chain([item]).collect(), at: At::Column(column), replaces: false })
    }
}

/// The number of a list item, the character of its mark, and the length of both.
fn marker(line: &[char]) -> Option<(Option<u32>, char, usize)> {
    let digits = line.iter().take_while(|c| c.is_ascii_digit()).count();
    let mark = *line.get(digits)?;
    let is_marker = match digits {
        0 => matches!(mark, '-' | '+' | '*'),
        1..=9 => matches!(mark, '.' | ')'),
        _ => false,
    };
    let is_end = line.get(digits + 1).is_none_or(|c| is_space_or_tab(*c));
    (is_marker && is_end).then(|| (text_of(&line[..digits]).parse().ok(), mark, digits + 1))
}

/// The text of a heading with number signs.
fn heading(line: &[char]) -> Option<String> {
    let level = line.iter().take_while(|c| **c == '#').count();
    let rest = &line[level..];
    if !(1..=6).contains(&level) || rest.first().is_some_and(|c| !is_space_or_tab(*c)) {
        return None;
    }
    let mut s = Scanner::new(rest);
    s.skip_space();
    let (start, mut end) = (s.at, s.at);
    // Number signs at the end do not count if a space comes before them.
    let mut may_end = true;
    while s.has_next() {
        match s.peek() {
            '#' if may_end => {
                s.skip_while(|c| c == '#');
                may_end = s.skip_space() > 0;
                if s.has_next() {
                    end = s.at;
                }
            }
            c if is_space_or_tab(c) => {
                may_end = true;
                s.skip();
            }
            _ => {
                may_end = false;
                s.skip();
                end = s.at;
            }
        }
    }
    Some(text_of(&rest[start..end]))
}

/// Whether the line before is a heading. The library also takes hyphens after one equals sign.
fn is_underline(line: &[char]) -> bool {
    let goes_on = |mark: char| line[1..].iter().skip_while(|c| **c == mark).all(|c| is_space_or_tab(*c));
    matches!(line[0], '=' | '-') && goes_on('-') || line[0] == '=' && goes_on('=')
}

fn fence(line: &[char]) -> Option<(char, usize)> {
    let length = line.iter().take_while(|c| matches!(c, '`' | '~')).count();
    let mark = line[0];
    let is_fence = length >= 3 && line[..length].iter().all(|c| *c == mark);
    (is_fence && !(mark == '`' && line[length..].contains(&'`'))).then_some((mark, length))
}

/// Where the last part of a line begins that has only one character, apart from spaces.
fn same_from(line: &[char]) -> usize {
    let mut last = None;
    let differs = |c: &char| !is_space_or_tab(*c) && *last.get_or_insert(*c) != *c;
    line.iter().rposition(differs).map_or(0, |i| i + 1)
}

/// For a line with only one character, apart from spaces. To look for others from each place where one can start would take too long.
fn is_break(line: &[char]) -> bool {
    matches!(line[0], '*' | '-' | '_') && line.iter().filter(|c| !is_space_or_tab(**c)).take(3).count() == 3
}

/// The kind of HTML block that starts with a line, by the numbers of the CommonMark specification.
fn html(line: &str) -> Option<u8> {
    const RAW: [&str; 4] = ["script", "pre", "style", "textarea"];
    const BLOCKS: [&str; 62] = [
        "address", "article", "aside", "base", "basefont", "blockquote", "body", "caption", "center",
        "col", "colgroup", "dd", "details", "dialog", "dir", "div", "dl", "dt", "fieldset", "figcaption",
        "figure", "footer", "form", "frame", "frameset", "h1", "h2", "h3", "h4", "h5", "h6", "head",
        "header", "hr", "html", "iframe", "legend", "li", "link", "main", "menu", "menuitem", "nav",
        "noframes", "ol", "optgroup", "option", "p", "param", "section", "source", "summary", "table",
        "tbody", "td", "tfoot", "th", "thead", "title", "tr", "track", "ul",
    ];
    let rest = line.strip_prefix('<')?;
    let split = |s: &str| {
        let end = s.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(s.len());
        (s[..end].to_ascii_lowercase(), s[end..].to_string())
    };
    let ends = |s: &str| is_line_end(s) || s.starts_with(is_space) || s.starts_with('>');
    let (name, after) = split(rest);
    if RAW.contains(&name.as_str()) && ends(&after) {
        return Some(1);
    }
    match rest.as_bytes() {
        [b'!', b'-', b'-', ..] => return Some(2),
        [b'?', ..] => return Some(3),
        [b'!', b'A'..=b'Z', ..] => return Some(4),
        _ if rest.starts_with("![CDATA[") => return Some(5),
        _ => {}
    }
    let (name, after) = split(rest.strip_prefix('/').unwrap_or(rest));
    if BLOCKS.contains(&name.as_str()) && (ends(&after) || after.starts_with("/>")) {
        return Some(6);
    }
    let line: Vec<char> = line.chars().collect();
    let end = inline::tag(&line, 0)?;
    let rest: String = line[end..].iter().skip_while(|c| is_space(**c)).collect();
    is_line_end(&rest).then_some(7)
}

/// Java's `$`, which also fits before the last line separator.
fn is_line_end(s: &str) -> bool {
    matches!(s, "" | "\u{85}" | "\u{2028}" | "\u{2029}")
}

fn ends_html(kind: u8, line: &str) -> bool {
    let line = || line.to_ascii_lowercase();
    match kind {
        1 => ["</script>", "</pre>", "</style>", "</textarea>"].iter().any(|t| line().contains(t)),
        2 => line().contains("-->"),
        3 => line().contains("?>"),
        4 => line().contains('>'),
        5 => line().contains("]]>"),
        _ => false,
    }
}

/// The number of columns, if the line separates the head of a table from its body.
fn separator(line: &[char]) -> Option<usize> {
    let mut columns = 0;
    let (mut bars, mut has_bar) = (0, false);
    let mut i = 0;
    while let Some(c) = line.get(i) {
        match c {
            ' ' | '\t' => i += 1,
            '|' => {
                i += 1;
                bars += 1;
                has_bar = true;
                if bars > 1 {
                    return None;
                }
            }
            '-' | ':' => {
                if bars == 0 && columns > 0 {
                    return None;
                }
                i += (*c == ':') as usize;
                let dashes = line[i..].iter().take_while(|c| **c == '-').count();
                if dashes == 0 {
                    return None;
                }
                i += dashes;
                i += (line.get(i) == Some(&':')) as usize;
                columns += 1;
                bars = 0;
            }
            _ => return None,
        }
    }
    has_bar.then_some(columns).filter(|n| *n > 0)
}

/// Splits a row at the bars that are not escaped.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim_start_matches(is_space_or_tab);
    let line = line.strip_prefix('|').map_or(line, |l| l.trim_end_matches(is_space_or_tab));
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.next_if_eq(&'|').is_some() => cell.push('|'),
            '|' => {
                look();
                cells.push(std::mem::take(&mut cell));
            }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() {
        cells.push(cell);
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All short lines, from each place in them, against the plain rule: three marks or more, and nothing else.
    #[test]
    fn breaks_are_found_from_each_place() {
        let marks = ['-', '*', ' ', 'a'];
        for n in 0..4usize.pow(7) {
            let line: Vec<char> = (0..7).map(|i| marks[n / 4usize.pow(i) % 4]).collect();
            let same = same_from(&line);
            for (from, first) in line.iter().enumerate().filter(|(_, c)| **c != ' ') {
                let rest: Vec<&char> = line[from..].iter().filter(|c| **c != ' ').collect();
                let expected = *first != 'a' && rest.len() >= 3 && rest.iter().all(|c| *c == first);
                assert_eq!(from >= same && is_break(&line[from..]), expected, "{line:?} from {from}");
            }
        }
    }
}
