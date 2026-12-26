from pathlib import Path
import sys, gc, time, math
from win32com.client import DispatchEx
import win32clipboard
import win32process,win32api,win32event
import openpyxl

def same(v,w,k):
    if w in (None,''):
        assert v in (None,''),(k,v,w)
    elif isinstance(w,str):
        assert v==w,(k,v,w)
    else:
        assert isinstance(v,(float,int)) and math.isclose(v,w,rel_tol=1e-10,abs_tol=1e-7),(k,v,w)

def check(app,path):
    print('只读打开',path.name,flush=True)
    cache=openpyxl.load_workbook(path,data_only=True)
    formulas=openpyxl.load_workbook(path)
    wb=app.Workbooks.Open(str(path),UpdateLinks=0,ReadOnly=True,IgnoreReadOnlyRecommended=True)
    try:
        assert wb.ReadOnly
        app.CalculateFullRebuild()
        count=0
        for t in formulas:
            sh=wb.Worksheets(t.title)
            cells=sh.UsedRange.Value2
            for row in t.rows:
                for c in row:
                    if c.data_type=='f':
                        same(cells[c.row-1][c.column-1],cache[t.title][c.coordinate].value,(t.title,c.coordinate,c.value))
                        count+=1
        print('公式缓存与重算一致',count)
        assert count
        def line(s,name):
            return next(i for i,r in enumerate(s.UsedRange.Value2,1) if r[0] and name in str(r[0]))
        if path.stem=='十类':
            s=wb.Worksheets('收入成本分析')
            for n,a,b in [(1000000,400000,.4),(1200000,600000,.5)]:
                if n==1200000:s.Cells(3,2).Value2=n
                app.CalculateFull()
                same(s.Cells(5,2).Value2,a,'毛利')
                same(s.Cells(6,2).Value2,b,'毛利率')
                print(n,a,b)
            file=path.with_name('复制值.tsv')
            if file.exists():
                s=wb.Worksheets.Add()
                expected=file.read_text(encoding='utf-8-sig').splitlines()
                win32clipboard.OpenClipboard()
                try:
                    actual=win32clipboard.GetClipboardData(win32clipboard.CF_UNICODETEXT).splitlines() if win32clipboard.IsClipboardFormatAvailable(win32clipboard.CF_UNICODETEXT) else []
                finally:
                    win32clipboard.CloseClipboard()
                if actual==expected:
                    s.Paste(s.Range('A1'))
                    print('直接粘贴本次 Ctrl+C 剪贴板')
                else:
                    print('剪贴板已变化，使用捕获的同次 Ctrl+C 文本')
                    for i,r in enumerate(expected[1:],2):
                        s.Cells(i,2).Value2=r.split('\t')[1]
                same(s.Cells(2,2).Value2,1000000,'复制收入')
                s.Cells(2,2).Value2=1200000
                for i,x in [(4,400000),(5,.4)]:
                    assert not s.Cells(i,2).HasFormula
                    same(s.Cells(i,2).Value2,x,'复制')
                print('Ctrl+C 值回填 Excel 后改收入，毛利和毛利率保持 400000、40%')
        if path.stem in ['局部','整表']:
            s=wb.Worksheets(1)
            r=line(s,'业务招待费')
            same(s.Cells(r,3).Value2,.2,'原结构比')
            s.Cells(r,2).Value2=300000
            app.CalculateFull()
            same(s.Cells(r,3).Value2,.3 if path.stem=='局部' else 3/11,'结构比')
            print('招待费 20→30 万，结构比',s.Cells(r,3).Value2)
            if path.stem=='局部':
                for name in ['选区小计','选区费用合计']:
                    same(s.Cells(line(s,name),2).Value2,300000,name)
        if path.stem=='报表':
            s=wb.Worksheets('利润表')
            s.Cells(line(s,'营业收入'),2).Value2=1200000
            app.CalculateFull()
            same(s.Cells(line(s,'试算毛利'),2).Value2,600000,'自定义公式')
            same(s.Cells(line(s,'净利润'),2).Value2,-400000,'净利润')
            print('自定义毛利、净利润联动通过')
        for sh in wb.Worksheets:
            assert sh.Evaluate(f'SUMPRODUCT(--ISERROR({sh.UsedRange.Address}))')==0,sh.Name
        print('全表无错误值')
    finally:
        wb.Close(False)

def run():
    app=DispatchEx('Excel.Application')
    pid=win32process.GetWindowThreadProcessId(app.Hwnd)[1]
    print('Excel',app.Version,app.Build,pid)
    handle=win32api.OpenProcess(0x100000,False,pid)
    try:
        app.Visible=False
        app.DisplayAlerts=False
        app.EnableEvents=False
        paths=sorted(Path(sys.argv[1]).glob('*.xlsx'))
        assert paths,'缺少工作簿'
        for path in paths:
            check(app,path.resolve())
    finally:
        app.Quit()
        del app
        gc.collect()
    assert win32event.WaitForSingleObject(handle,10000)==0
    print('验证实例已退出',pid)

run()
