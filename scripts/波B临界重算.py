"""读取 Rust 测试输出的程序值和工作簿，逐格比较缓存与 Excel 实际重算值。"""
import gc
import json
from pathlib import Path
import sys

import openpyxl
import win32api
import win32event
import win32process
from win32com.client import DispatchEx


def check(app, path):
    rows = json.loads(path.with_suffix(".json").read_text(encoding="utf-8"))
    expected = {row[0]: row[1] for row in rows}
    keys = "临界 负临界 负截位 负除数 截位上界 连乘连除 逐步截位 小数加法 小数乘法 浮点尾差".split()
    frozen = ["常数有效位", "超限引用源", "超限引用", "超限常量", "中间超限", "乘积超限"]
    cache = openpyxl.load_workbook(path, data_only=True)["利润表"]
    book = app.Workbooks.Open(str(path), UpdateLinks=0, ReadOnly=True)
    try:
        assert book.ReadOnly and expected["营业收入"] == "1.00"
        sheet = book.Worksheets("利润表")
        app.CalculateFullRebuild()
        cells = {row[0].value: row[1] for row in cache.rows}
        assert "精度保护" in sheet.Range("A1").Value2
        long_cell = cells["长金额"]
        live_long = sheet.Range(long_cell.coordinate)
        assert not live_long.HasFormula
        assert expected["长金额"] == long_cell.value == live_long.Value2 == "1000000000000.0001"
        errors = []
        for key in keys + frozen:
            cell = cells[key]
            live = sheet.Range(cell.coordinate)
            values = float(expected[key]), cell.value, live.Value2
            print(key, "程序、缓存、重算", *values, live.Formula)
            if bool(live.HasFormula) != (key in keys) or len(set(values)) != 1:
                errors.append(key)
        if errors:
            return errors
        sheet.Range(cells["营业收入"].coordinate).Value2 = 2
        app.CalculateFullRebuild()
        assert sheet.Range(cells["临界"].coordinate).Value2 == 100
        assert sheet.Range(cells["超限常量"].coordinate).Value2 == 100
        print("收入改为 2 元后临界值联动至 100 元")
    finally:
        book.Close(False)


app = DispatchEx("Excel.Application")
pid = win32process.GetWindowThreadProcessId(app.Hwnd)[1]
handle = win32api.OpenProcess(0x100000, False, pid)
try:
    print("Excel", app.Version, app.Build, pid)
    assert app.Version == "16.0"
    app.Visible = app.EnableEvents = app.DisplayAlerts = False
    errors = check(app, Path(sys.argv[1]).resolve())
finally:
    app.Quit()
    del app
    gc.collect()
    assert win32event.WaitForSingleObject(handle, 90000) == 0
    print("验证实例已退出", pid)
assert not errors, errors
