//! Reads spreadsheets (through calamine) into tables, one per sheet, with the
//! cells written the way a person reads them.

use std::fs::File;
use std::path::Path;

use calamine::{Data, ExcelDateTime, Reader as _, open_workbook_auto};

use crate::office::{OfficeError, corrupt};
use crate::pdfgen::Block;

/// Maximum dense area and number of stored cells per streamed worksheet.
const MAX_SHEET_CELLS: usize = 1_000_000;

pub fn blocks(path: &Path) -> Result<Vec<Block>, OfficeError> {
    let mut workbook = open_workbook_auto(path).map_err(corrupt)?;
    let mut blocks = Vec::new();
    for name in workbook.sheet_names() {
        let range = match &mut workbook {
            calamine::Sheets::Xlsx(xlsx) => bounded_xlsx_range(xlsx, &name)?,
            _ => workbook.worksheet_range(&name).map_err(corrupt)?,
        };
        let rows: Vec<Vec<String>> = range
            .rows()
            .map(|row| row.iter().map(cell_text).collect())
            .filter(|row: &Vec<String>| row.iter().any(|cell| !cell.is_empty()))
            .collect();
        if !blocks.is_empty() {
            blocks.push(Block::PageBreak);
        }
        blocks.push(Block::Heading(2, name));
        if !rows.is_empty() {
            blocks.push(Block::Table(rows));
        }
    }
    Ok(blocks)
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{f:.0}"),
        Data::DateTime(when) => date_text(when),
        other => other.to_string(),
    }
}

/// A date, a time or a length of time. The order year, month, day reads the
/// same everywhere, unlike the short forms of each country.
fn date_text(when: &ExcelDateTime) -> String {
    if when.is_duration() {
        let seconds = (when.as_f64().abs() * 86_400.0).round() as u64;
        let sign = if when.as_f64() < 0.0 { "-" } else { "" };
        let (minutes, seconds) = (seconds / 60, seconds % 60);
        return format!("{sign}{}:{:02}:{seconds:02}", minutes / 60, minutes % 60);
    }
    let (year, month, day, hour, minute, second, _) = when.to_ymd_hms_milli();
    let time = if second == 0 {
        format!("{hour:02}:{minute:02}")
    } else {
        format!("{hour:02}:{minute:02}:{second:02}")
    };
    // Below one day there is no date, only the time.
    if when.as_f64() < 1.0 {
        return time;
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    if (hour, minute, second) == (0, 0, 0) {
        date
    } else {
        format!("{date} {time}")
    }
}

/// The decimals a number format shows, if it shows percentages.
fn percent_decimals(format: &str) -> Option<usize> {
    let mut decimals = None;
    let mut percent = false;
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        match c {
            // The first part is for positive numbers; the others look alike.
            ';' => break,
            '\\' | '_' | '*' => {
                chars.next();
            }
            '"' => {
                chars.by_ref().find(|c| *c == '"');
            }
            '%' => percent = true,
            '.' => decimals = Some(0),
            '0' | '#' | '?' => decimals = decimals.map(|n: usize| n + 1),
            _ => {}
        }
    }
    percent.then(|| decimals.unwrap_or(0))
}

/// Check actual cells before Calamine allocates their bounding rectangle.
/// Declared XML dimensions can be missing or false, so never use them as a guard.
fn bounded_xlsx_range(
    workbook: &mut calamine::Xlsx<std::io::BufReader<File>>,
    name: &str,
) -> Result<calamine::Range<calamine::Data>, OfficeError> {
    use calamine::{Cell, DataRef, Range, XlsxError};

    let mut reader = match workbook.worksheet_cells_reader(name) {
        Ok(reader) => reader,
        // Match Calamine's handling of chart sheets.
        Err(XlsxError::NotAWorksheet(_)) => return Ok(Range::empty()),
        Err(e) => return Err(corrupt(e)),
    };
    let percents: Vec<Option<usize>> = reader
        .styles()
        .iter()
        .map(|style| percent_decimals(&style.number_format.as_ref()?.format_code))
        .collect();
    let mut cells = Vec::new();
    let (mut min_row, mut min_col) = (u32::MAX, u32::MAX);
    let (mut max_row, mut max_col) = (0, 0);
    while let Some((cell, style)) = reader.next_cell_with_style_id().map_err(corrupt)? {
        if matches!(cell.get_value(), DataRef::Empty) {
            continue;
        }
        let (row, col) = cell.get_position();
        min_row = min_row.min(row);
        min_col = min_col.min(col);
        max_row = max_row.max(row);
        max_col = max_col.max(col);
        // Widen before arithmetic, including on 32-bit targets.
        let height = u64::from(max_row) - u64::from(min_row) + 1;
        let width = u64::from(max_col) - u64::from(min_col) + 1;
        if height > MAX_SHEET_CELLS as u64
            || width > MAX_SHEET_CELLS as u64
            || height * width > MAX_SHEET_CELLS as u64
            || cells.len() >= MAX_SHEET_CELLS
        {
            return Err(corrupt("Spreadsheet exceeds the cell allocation limit"));
        }
        let value = Data::from(cell.get_value().clone());
        // Calamine tells dates from numbers, but not percentages.
        let value = match (&value, percents.get(style).copied().flatten()) {
            (Data::Float(part), Some(decimals)) => {
                Data::String(format!("{:.decimals$}%", part * 100.0))
            }
            _ => value,
        };
        cells.push(Cell::new((row, col), value));
    }
    // Calamine 0.39 has its own cell limit; ours above fires first.
    Range::from_sparse(cells).map_err(corrupt)
}
