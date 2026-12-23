#!/usr/bin/env python3
"""Generate realistic sample files (samples/) and rigorous test fixtures (tests/fixtures/)
using openpyxl and standard library so Gridlet is tested against real external writers."""

import csv
import datetime
import os
import random
import zipfile

import openpyxl
from openpyxl.styles import Alignment, Border, Font, PatternFill, Side
from openpyxl.utils import get_column_letter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SAMPLES_DIR = os.path.join(ROOT, "samples")
FIXTURES_DIR = os.path.join(ROOT, "tests", "fixtures")
os.makedirs(SAMPLES_DIR, exist_ok=True)
os.makedirs(FIXTURES_DIR, exist_ok=True)


def make_sales_sample(path):
    rng = random.Random(42)
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "Sales"

    headers = [
        "Order ID", "Date", "Region", "Rep", "Customer",
        "Product", "Category", "Qty", "Unit Price", "Discount",
        "Total", "Status", "Notes",
    ]
    ws.append(headers)

    hdr_fill = PatternFill("solid", fgColor="1A73E8")
    hdr_font = Font(bold=True, color="FFFFFF", size=10)
    thin = Side(style="thin", color="DADCE0")
    border = Border(bottom=thin, top=thin, left=thin, right=thin)
    alt_fill = PatternFill("solid", fgColor="F8F9FA")

    for c in range(1, len(headers) + 1):
        cell = ws.cell(row=1, column=c)
        cell.fill = hdr_fill
        cell.font = hdr_font
        cell.alignment = Alignment(horizontal="center", vertical="center")
        cell.border = border

    regions = ["North", "South", "East", "West", "APAC"]
    reps = ["Alice Kim", "Ben Ortiz", "Carla Novak", "David Park", "Elena Rossi", "Somchai T."]
    customers = [
        "Acme Corp", "Northwind Traders", "Bluebird Café", "Vertex Labs",
        "Solstice Media", "Harbor Freight Co.", "Zenith Logistics", "Kestrel Systems",
        "Pacific Design", "Redwood Bio",
    ]
    products = [
        ("Standing Desk Pro", "Furniture", 649.0),
        ("Ergonomic Chair", "Furniture", 429.0),
        ("4K Monitor 27\"", "Hardware", 389.0),
        ("Mechanical Keyboard", "Hardware", 139.0),
        ("USB-C Dock", "Hardware", 189.0),
        ("Team Suite Annual", "Software", 1200.0),
        ("Analytics Add-on", "Software", 350.0),
        ("LED Desk Lamp", "Accessories", 68.5),
        ("Webcam HD", "Accessories", 95.0),
        ("Noise-Cancel Headset", "Hardware", 249.0),
    ]
    statuses = ["Paid", "Paid", "Paid", "Pending", "Overdue", "Refunded"]
    notes_pool = ["", "", "", "Priority delivery", "Net 30 terms", "Follow up Q4", "Discount approved", "Repeat client"]

    base_date = datetime.date(2026, 1, 5)
    for i in range(120):
        r = i + 2
        oid = f"ORD-{2026000 + i + 1}"
        dt = base_date + datetime.timedelta(days=rng.randint(0, 320))
        region = rng.choice(regions)
        rep = rng.choice(reps)
        cust = rng.choice(customers)
        prod, cat, price = rng.choice(products)
        qty = rng.randint(1, 15)
        disc = rng.choice([0.0, 0.0, 0.05, 0.10, 0.15, 0.20])
        status = rng.choice(statuses)
        note = rng.choice(notes_pool)
        if i == 17:
            cust = ""  # deliberate blank cell for filter testing
        if i == 31:
            note = "URGENT: check invoice #31 & resend"
        ws.append([oid, dt, region, rep, cust, prod, cat, qty, price, disc, f"=H{r}*I{r}*(1-J{r})", status, note])
        # Compute cached? openpyxl doesn't compute formulas, Gridlet calculates them live!
        ws.cell(r, 2).number_format = "yyyy-mm-dd"
        ws.cell(r, 9).number_format = "$#,##0.00"
        ws.cell(r, 10).number_format = "0%"
        ws.cell(r, 11).number_format = "$#,##0.00"
        if i % 2 == 1:
            for c in range(1, len(headers) + 1):
                ws.cell(r, c).fill = alt_fill
        if status == "Overdue":
            ws.cell(r, 12).font = Font(bold=True, color="D93025")
        elif status == "Paid":
            ws.cell(r, 12).font = Font(bold=True, color="188038")

    # Totals row? Keep clean data table for easy filtering, put summary on Sheet 2!
    widths = [13, 12, 9, 15, 20, 22, 13, 6, 12, 10, 13, 11, 28]
    for i, w in enumerate(widths, 1):
        ws.column_dimensions[get_column_letter(i)].width = w
    ws.freeze_panes = "A2"
    ws.auto_filter.ref = f"A1:M121"

    # Sheet 2: Summary (cross-sheet formulas!)
    ws2 = wb.create_sheet("Summary")
    ws2.append(["Metric", "Value"])
    ws2.cell(1, 1).font = Font(bold=True)
    ws2.cell(1, 2).font = Font(bold=True)
    rows2 = [
        ("Total Orders", "=COUNTA(Sales!A2:A121)"),
        ("Total Units Sold", "=SUM(Sales!H2:H121)"),
        ("Gross Revenue", "=SUM(Sales!K2:K121)"),
        ("Average Order Value", "=AVERAGE(Sales!K2:K121)"),
        ("Max Single Order", "=MAX(Sales!K2:K121)"),
        ("Paid Orders", '=COUNTIF(Sales!L2:L121,"Paid")'),
        ("Overdue Orders", '=COUNTIF(Sales!L2:L121,"Overdue")'),
        ("North Region Revenue", '=SUMIF(Sales!C2:C121,"North",Sales!K2:K121)'),
        ("APAC Region Revenue", '=SUMIF(Sales!C2:C121,"APAC",Sales!K2:K121)'),
        ("Blank Customers", "=COUNTBLANK(Sales!E2:E121)"),
    ]
    for idx, (label, formula) in enumerate(rows2, start=2):
        ws2.cell(idx, 1, label)
        ws2.cell(idx, 2, formula)
        if "Revenue" in label or "Value" in label or "Order" in label and "Total Orders" not in label and "Paid" not in label and "Overdue" not in label:
            ws2.cell(idx, 2).number_format = "$#,##0.00"
    ws2.column_dimensions["A"].width = 24
    ws2.column_dimensions["B"].width = 16

    # Sheet 3: Team directory
    ws3 = wb.create_sheet("Team")
    ws3.append(["ID", "Name", "Department", "City", "Salary", "Remote", "Start Date"])
    team = [
        ("E001", "Alice Kim", "Sales", "Seattle", 98500, True, datetime.date(2022, 3, 14)),
        ("E002", "Ben Ortiz", "Sales", "Austin", 91000, False, datetime.date(2023, 7, 1)),
        ("E003", "Carla Novak", "Engineering", "Berlin", 124000, True, datetime.date(2021, 11, 8)),
        ("E004", "David Park", "Support", "Toronto", 72000, True, datetime.date(2024, 1, 22)),
        ("E005", "Elena Rossi", "Marketing", "Milan", 86500, False, datetime.date(2022, 9, 5)),
        ("E006", "Somchai Tanawat", "Operations", "Bangkok", 68000, False, datetime.date(2023, 4, 17)),
    ]
    for idx, row in enumerate(team, start=2):
        ws3.append(list(row))
        ws3.cell(idx, 5).number_format = "$#,##0"
        ws3.cell(idx, 7).number_format = "yyyy-mm-dd"
    for c in range(1, 8):
        ws3.cell(1, c).font = Font(bold=True)
        ws3.column_dimensions[get_column_letter(c)].width = 16

    wb.save(path)


def make_openpyxl_edge_cases(path):
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "EdgeCases"

    # Special chars, XML entities, Unicode, emoji, Thai, Japanese, multiline, leading/trailing spaces
    ws["A1"] = "Key"
    ws["B1"] = "Value"
    ws["C1"] = "Note"
    for c in ("A1", "B1", "C1"):
        ws[c].font = Font(bold=True, italic=True, underline="single", strike=True, color="1A73E8", size=12)
        ws[c].fill = PatternFill("solid", fgColor="E8F0FE")

    ws["A2"] = "XML Entities"
    ws["B2"] = 'A & B < C > D "quoted" \'single\''
    ws["C2"] = "Line 1\nLine 2\n  indented  "
    ws["C2"].alignment = Alignment(wrap_text=True, horizontal="left", vertical="top")

    ws["A3"] = "Unicode"
    ws["B3"] = "สวัสดีครับ • こんにちは • Café 🚀"
    ws["C3"] = "   leading and trailing   "

    ws["A4"] = "Excel 1900 Date"
    ws["B4"] = datetime.date(2026, 12, 19)
    ws["B4"].number_format = "yyyy-mm-dd"

    ws["A5"] = "Currency"
    ws["B5"] = -12345.67
    ws["B5"].number_format = "$#,##0.00"

    ws["A6"] = "Percent"
    ws["B6"] = 0.1875
    ws["B6"].number_format = "0.00%"

    ws["A7"] = "Boolean True"
    ws["B7"] = True
    ws["A8"] = "Boolean False"
    ws["B8"] = False

    ws["A9"] = "Supported Formula"
    ws["B9"] = "=SUM(B5:B6)"
    ws["A10"] = "Negative Calc"
    ws["B10"] = "=ABS(B5)"
    ws["A11"] = "Error Div0"
    ws["B11"] = "=1/0"

    # Merged cells
    ws.merge_cells("A13:C13")
    ws["A13"] = "Merged Banner Row"
    ws["A13"].alignment = Alignment(horizontal="center")

    # Border cell
    thin = Side(style="thin", color="000000")
    ws["A14"] = "Bordered"
    ws["A14"].border = Border(top=thin, bottom=thin, left=thin, right=thin)

    # Hidden row & col
    ws["A15"] = "HiddenRowData"
    ws.row_dimensions[15].hidden = True
    ws.column_dimensions["F"].hidden = True
    ws["F1"] = "HiddenCol"

    ws.freeze_panes = "B2"
    ws.column_dimensions["A"].width = 22
    ws.column_dimensions["B"].width = 36
    ws.column_dimensions["C"].width = 28

    # Second sheet with spaces & apostrophe in name!
    ws2 = wb.create_sheet("Q1 '26 Notes")
    ws2["A1"] = "Item"
    ws2["B1"] = "Cost"
    ws2["A2"] = "Alpha"
    ws2["B2"] = 250
    ws2["A3"] = "Beta"
    ws2["B3"] = 750
    ws2["B4"] = "=SUM(B2:B3)"

    wb.save(path)


def make_1904_xlsx(path):
    """Minimal valid XLSX with date1904='1' (Mac Excel epoch)."""
    wb = openpyxl.Workbook()
    wb.epoch = openpyxl.utils.datetime.CALENDAR_MAC_1904
    ws = wb.active
    ws.title = "MacDates"
    ws["A1"] = "Date"
    ws["A2"] = datetime.date(2026, 6, 15)
    ws["A2"].number_format = "yyyy-mm-dd"
    wb.save(path)


def make_cached_unsupported_xlsx(path):
    """Inject a real cached value alongside an unsupported function (=XLOOKUP(...))
    to confirm Gridlet preserves cached values instead of clobbering them with #NAME?."""
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", """<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>""")
        zf.writestr("_rels/.rels", """<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>""")
        zf.writestr("xl/workbook.xml", """<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Cached" sheetId="1" r:id="rId1"/></sheets>
</workbook>""")
        zf.writestr("xl/_rels/workbook.xml.rels", """<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>""")
        zf.writestr("xl/worksheets/sheet1.xml", """<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>CachedLookup</t></is></c>
      <c r="B1" t="str"><f>XLOOKUP("k",C1:C5,D1:D5)</f><v>CachedWinner</v></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>RichInline</t><rPh><t>IGNOREME</t></rPh></is></c>
      <c r="B2"><v>42.5</v></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>Escape_x000A_Test</t></is></c>
      <c r="B3" t="e"><v>#N/A</v></c>
    </row>
  </sheetData>
</worksheet>""")


def make_large_xlsx(path, nrows=10000):
    wb = openpyxl.Workbook(write_only=True)
    ws = wb.create_sheet("BigData")
    ws.append(["ID", "Date", "Region", "Category", "Owner", "Qty", "Price", "Discount", "Revenue", "Status"])
    regions = ["North", "South", "East", "West", "Central"]
    cats = ["Alpha", "Beta", "Gamma", "Delta"]
    owners = ["Alice", "Bob", "Carol", "Dave", "Eve"]
    statuses = ["Open", "Closed", "Pending", "Escalated"]
    rng = random.Random(99)
    base = datetime.date(2025, 1, 1)
    for i in range(1, nrows + 1):
        q = rng.randint(1, 50)
        p = round(rng.uniform(10.0, 500.0), 2)
        d = rng.choice([0.0, 0.05, 0.1, 0.15])
        ws.append([
            f"TX-{i:06d}",
            (base + datetime.timedelta(days=i % 365)).isoformat(),
            regions[i % 5],
            cats[i % 4],
            owners[i % 5],
            q, p, d, round(q * p * (1.0 - d), 2),
            statuses[i % 4],
        ])
    wb.save(path)


def make_ods(path, multi=True):
    manifest = """<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
  <manifest:file-entry manifest:full-path="/" manifest:version="1.2" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"""
    sheet2 = ""
    if multi:
        sheet2 = """
      <table:table table:name="Summary">
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>Total Tasks</text:p></table:table-cell>
          <table:table-cell office:value-type="float" office:value="3"><text:p>3</text:p></table:table-cell>
        </table:table-row>
      </table:table>"""
    content = f"""<?xml version="1.0" encoding="UTF-8"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  office:version="1.2">
  <office:body>
    <office:spreadsheet>
      <table:table table:name="Tasks">
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>Task</text:p></table:table-cell>
          <table:table-cell office:value-type="string"><text:p>Hours</text:p></table:table-cell>
          <table:table-cell office:value-type="string"><text:p>Done</text:p></table:table-cell>
          <table:table-cell office:value-type="string"><text:p>Due</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>Design<text:s text:c="2"/>UI</text:p></table:table-cell>
          <table:table-cell office:value-type="float" office:value="12.5"><text:p>12.5</text:p></table:table-cell>
          <table:table-cell office:value-type="boolean" office:boolean-value="true"><text:p>TRUE</text:p></table:table-cell>
          <table:table-cell office:value-type="date" office:date-value="2026-12-20"><text:p>2026-12-20</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>Build<text:line-break/>Engine</text:p></table:table-cell>
          <table:table-cell office:value-type="float" office:value="24"><text:p>24</text:p></table:table-cell>
          <table:table-cell office:value-type="boolean" office:boolean-value="true"><text:p>TRUE</text:p></table:table-cell>
          <table:table-cell office:value-type="date" office:date-value="2026-12-22"><text:p>2026-12-22</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>Verify</text:p></table:table-cell>
          <table:table-cell office:value-type="float" office:value="7.5"><text:p>7.5</text:p></table:table-cell>
          <table:table-cell office:value-type="boolean" office:boolean-value="false"><text:p>FALSE</text:p></table:table-cell>
          <table:table-cell office:value-type="date" office:date-value="2026-12-24"><text:p>2026-12-24</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>Total</text:p></table:table-cell>
          <table:table-cell office:value-type="float" office:value="0" table:formula="of:=SUM([.B2:.B4])"><text:p>0</text:p></table:table-cell>
          <table:table-cell table:number-columns-repeated="2"/>
        </table:table-row>
        <table:table-row table:number-rows-repeated="1048000">
          <table:table-cell table:number-columns-repeated="1024"/>
        </table:table-row>
      </table:table>{sheet2}
    </office:spreadsheet>
  </office:body>
</office:document-content>"""
    with zipfile.ZipFile(path, "w") as zf:
        zf.writestr("mimetype", "application/vnd.oasis.opendocument.spreadsheet", compress_type=zipfile.ZIP_STORED)
        zf.writestr("META-INF/manifest.xml", manifest, compress_type=zipfile.ZIP_DEFLATED)
        zf.writestr("content.xml", content, compress_type=zipfile.ZIP_DEFLATED)


def make_csv_samples():
    # Samples: expenses_tracker.csv
    with open(os.path.join(SAMPLES_DIR, "expenses_tracker.csv"), "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(["Date", "Vendor", "Category", "Payment", "Amount", "Tax %", "Reimbursable", "Notes"])
        data = [
            ["2026-11-01", "CloudHost Inc.", "Software", "Card", "$149.00", "7%", "TRUE", "Monthly server bill"],
            ["2026-11-03", "Bluebird Café", "Meals", "Cash", "$18.50", "0%", "TRUE", "Client coffee meeting"],
            ["2026-11-05", "Metro Rail", "Travel", "Card", "$42.00", "0%", "TRUE", "Airport express"],
            ["2026-11-08", "Paper & Co, LLC", "Supplies", "Card", "$87.25", "7%", "TRUE", 'Includes "archival" folders, pens'],
            ["2026-11-12", "FastNet Fiber", "Utilities", "ACH", "$79.99", "7%", "FALSE", "Office internet"],
            ["2026-11-15", "Delta Air", "Travel", "Card", "$412.80", "0%", "TRUE", "Line 1\nConfirmation #DL8821"],
            ["2026-11-19", "", "Misc", "Cash", "$12.00", "0%", "FALSE", ""],
            ["2026-11-21", "Acme Hardware", "Supplies", "Card", "$235.40", "7%", "TRUE", "Standing desk cable kit"],
        ]
        w.writerows(data)

    # Samples: european_orders.csv (semicolon + UTF-8 BOM + accents + leading zero postal codes)
    with open(os.path.join(SAMPLES_DIR, "european_orders.csv"), "w", newline="", encoding="utf-8-sig") as f:
        w = csv.writer(f, delimiter=";")
        w.writerow(["OrderID", "Customer", "City", "Postal", "Amount", "Status"])
        w.writerows([
            ["EU-01", "José García", "Madrid", "02801", "€1,250.00", "Shipped"],
            ["EU-02", "François Dupont", "Paris", "07501", "€840.50", "Pending"],
            ["EU-03", "Lukas Müller", "München", "08033", "€2,100.00", "Delivered"],
            ["EU-04", "Anna Meier", "Zürich", "08001", "€490.00", "Shipped"],
        ])

    # Samples: inventory_25k.csv
    make_large_csv(os.path.join(SAMPLES_DIR, "inventory_25k.csv"), 25_000)

    # Fixtures: large_50k.csv
    make_large_csv(os.path.join(FIXTURES_DIR, "large_50k.csv"), 50_000)

    # Fixtures: messy_rfc4180.csv
    messy = (
        "\ufeffID,Zip,BigID,Amount,Rate,Sci,Note\r\n"
        '1,00123,123456789012345678,$1234.56,12.5%,1.5e3,"Hello, ""world""\nLine two"\r\n'
        "2,08099,987654321098765432,-$50.00,0%,2.5e-2,Simple\r\n"
        "3,00001,,0,100%,42\r\n"  # ragged short row
    )
    with open(os.path.join(FIXTURES_DIR, "messy_rfc4180.csv"), "wb") as f:
        f.write(messy.encode("utf-8"))

    # Fixtures: latin1_legacy.csv (Windows-1252)
    latin = "Name,City,Price,Note\r\nRené,Zürich,€99,café — naïve\r\n"
    with open(os.path.join(FIXTURES_DIR, "latin1_legacy.csv"), "wb") as f:
        f.write(latin.encode("cp1252"))

    # Fixtures: tabs.tsv & pipes.psv
    with open(os.path.join(FIXTURES_DIR, "tabs.tsv"), "w", encoding="utf-8") as f:
        f.write("Code\tItem\tPrice\nA1\tWidget\t19.99\nB2\tGadget\t45.00\n")
    with open(os.path.join(FIXTURES_DIR, "pipes.psv"), "w", encoding="utf-8") as f:
        f.write("Key|Val|Flag\nk1|hello|TRUE\nk2|world|FALSE\n")


def make_large_csv(path, nrows):
    rng = random.Random(123)
    warehouses = ["SEA-1", "AUS-2", "BER-3", "BKK-4", "TYO-5"]
    categories = ["Electronics", "Furniture", "Apparel", "Office", "Hardware"]
    statuses = ["In Stock", "Low Stock", "Backorder", "Discontinued"]
    with open(path, "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(["SKU", "Product", "Category", "Warehouse", "Qty", "UnitCost", "Retail", "Status", "Updated", "Manager", "Margin", "Notes"])
        for i in range(1, nrows + 1):
            cost = round(rng.uniform(5.0, 250.0), 2)
            retail = round(cost * rng.uniform(1.25, 2.1), 2)
            margin = f"{round((retail - cost) / retail * 100, 1)}%"
            w.writerow([
                f"SKU-{i:06d}",
                f"Item {i % 500} Series {chr(65 + i % 26)}",
                categories[i % 5],
                warehouses[i % 5],
                rng.randint(0, 500),
                f"${cost:.2f}",
                f"${retail:.2f}",
                statuses[i % 4],
                f"2026-{(i % 12) + 1:02d}-{(i % 28) + 1:02d}",
                f"Mgr-{(i % 20) + 1:02d}",
                margin,
                "Promo eligible" if i % 17 == 0 else ("Check supplier" if i % 29 == 0 else ""),
            ])


def make_malformed_and_misnamed():
    # Misnamed XLSX with .csv extension
    make_1904_xlsx(os.path.join(FIXTURES_DIR, "misnamed_xlsx_as.csv"))
    # Misnamed TSV with .xls extension
    with open(os.path.join(FIXTURES_DIR, "misnamed_tsv_as.xls"), "w", encoding="utf-8") as f:
        f.write("Acct\tBalance\n1001\t2500.50\n1002\t980.00\n")
    # Corrupt / truncated archives
    valid_bytes = open(os.path.join(FIXTURES_DIR, "openpyxl_edge_cases.xlsx"), "rb").read()
    with open(os.path.join(FIXTURES_DIR, "corrupt_truncated.xlsx"), "wb") as f:
        f.write(valid_bytes[: max(40, len(valid_bytes) // 3)])
    with open(os.path.join(FIXTURES_DIR, "corrupt_garbage.xlsx"), "wb") as f:
        f.write(b"\x50\x4b\x03\x04NOT_A_REAL_ZIP_AT_ALL" * 10)
    with open(os.path.join(FIXTURES_DIR, "empty.csv"), "wb") as f:
        f.write(b"")


if __name__ == "__main__":
    make_sales_sample(os.path.join(SAMPLES_DIR, "sales_report_2026.xlsx"))
    make_ods(os.path.join(SAMPLES_DIR, "project_tasks.ods"), multi=True)
    make_openpyxl_edge_cases(os.path.join(FIXTURES_DIR, "openpyxl_edge_cases.xlsx"))
    make_1904_xlsx(os.path.join(FIXTURES_DIR, "sample_1904.xlsx"))
    make_cached_unsupported_xlsx(os.path.join(FIXTURES_DIR, "cached_unsupported.xlsx"))
    make_large_xlsx(os.path.join(FIXTURES_DIR, "large_10k.xlsx"), 10_000)
    make_ods(os.path.join(FIXTURES_DIR, "multi_sheet.ods"), multi=True)
    make_csv_samples()
    make_malformed_and_misnamed()
    print("Fixtures and samples generated successfully!")
