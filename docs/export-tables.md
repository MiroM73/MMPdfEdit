# Export tables to Excel (XLSX) and CSV

**Convert → Export Tables…** writes the tables of the open document into a spreadsheet. The open file is not changed.

Pick the pages (all, the page in view or a range), the format and how the tables are laid out, and *Export*; the program
asks for the file name.

| Choice | Excel (.xlsx) | CSV |
|---|---|---|
| Every table on its own (default) | a sheet per table (`Table 1`, `Table 2` …) | files `name-1.csv`, `name-2.csv` … (also when there is one table); the program asks before it replaces existing ones |
| All below each other | one sheet, an empty row between the tables | one file, an empty line between the tables |

For CSV the separator is a **semicolon** (default), a **comma** or a **tab**. The files are UTF-8 with a byte order mark
and CRLF line ends. The choices are remembered.

From the command line: `mmpdfedit invoice.pdf --convert xlsx` (a sheet per table) or `--convert csv` (one file,
semicolons), with `--page N` and `--output FILE`. See [command-line.md](command-line.md).

## Which tables

The tables are those the [export to Word](convert-to-word.md) recognises: tables drawn with rules, with horizontal rules
only, and tables without rules when that is safe. Merged cells stay merged (in CSV the value is in the top left field and
the others are empty), and a table that goes on over a page break is one table. Running headers, footers and page
numbers are left out. A scan needs **Convert → OCR…** first.

When no table is found the program says so and writes nothing; an existing file keeps its content.

## Numbers

A cell becomes a number, so that it can be summed, only when its **whole** text is one:

- an optional minus sign, digits, an optional decimal part with a comma or a point (`0,125` is a decimal: a group of
  digits cannot begin with 0);
- digits grouped by three with spaces, apostrophes, points or commas: `1 234,50`, `1.234,50`, `1,234.50`, `1'234`.
  With two different separators the last one is the decimal one;
- the shown decimals and the grouping are kept as the number format of the cell.

**What could be meant in two ways stays text:**

- `1,234` or `1.234` alone, unless other cells of the same column show what the separator means and none contradicts it;
- digits grouped by spaces without decimals, such as `421 905 123` (a phone or account number), unless the column has
  other signs of amounts: a number with decimals, groups of different lengths (`1 250`, `12 500`), or, for
  up to six digits, a whole number below 1000 (`950`, `1 250`);
- codes with leading zeros (`007`), a leading `+`, more than 15 significant digits;
- percentages, amounts with a currency, dates written with separators that are no number, anything in brackets;
- a cell with several lines or paragraphs, and every cell of a header row.

Text that looks like a date but is also a number (`12.2027`) is read as a number.

## Formulas

Text from a PDF never becomes a formula. In XLSX every text is stored as text. In CSV a field that starts with `=`, `+`,
`-`, `@`, a tab or a carriage return (also after spaces) gets an apostrophe in front; recognised negative numbers are not
changed.

## XLSX or CSV

A CSV file does not say what its fields are. A spreadsheet that opens it may still turn `007` into 7, or read digits or a
date its own way. **XLSX keeps text as text** (codes, phone and account numbers); use CSV only where the other program
needs it.

## Permissions

Documents whose permissions forbid copying text cannot be exported (the owner password allows it: Protect → Enter Owner
Password…).
