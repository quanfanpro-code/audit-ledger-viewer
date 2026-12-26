from pathlib import Path
import sys,gc,math,win32api,win32event,win32process
from win32com.client import DispatchEx
# 分别读取未重算的缓存和公式。改数仅在独立的只读 Excel 实例内进行。
import openpyxl
directory=Path(sys.argv[1])
files=sorted(directory.glob('*.xlsx'))
assert len(files)==13
app=DispatchEx('Excel.Application')
pid=win32process.GetWindowThreadProcessId(app.Hwnd)[1]
handle=win32api.OpenProcess(0x100000,False,pid)
print('Excel',app.Version,app.Build,pid)
def check(f):
    wb=openpyxl.load_workbook(f)
    end='收支净额' if f.stem.startswith('民非') else '本年净收益' if f.stem.startswith('农村') else '净利润'
    subtotal={'银行':'利息净收入','证券':'手续费及佣金净收入','民非':'收入合计','农村':'经营收益'}.get(f.stem[:2],'营业利润')
    subtotal={'保险·旧准则':'已赚保费','保险·新准则':'保险服务业绩','一般企业·2026列报':'持续经营利润'}.get(f.stem,subtotal)
    for sheet,targets in zip(wb.worksheets,[['平衡差额','权益合计','资产合计'],[end,subtotal]]):
        formulas={r[0].value for r in sheet if r[-1].data_type=='f'}
        assert set(targets)<=formulas,(f.name,targets,formulas)
    cache=openpyxl.load_workbook(f,data_only=True)
    excel=app.Workbooks.Open(str(f.resolve()),UpdateLinks=0,ReadOnly=True,IgnoreReadOnlyRecommended=True)
    try:
        assert excel.ReadOnly
        app.CalculateFullRebuild()
        n=0
        for sheet in wb:
            live=excel.Worksheets(sheet.title)
            cells=live.UsedRange.Value2
            assert live.Evaluate(f'SUMPRODUCT(--ISERROR({live.UsedRange.Address}))')==0
            for row in sheet:
                for c in row:
                    if c.data_type!='f':continue
                    a=cells[c.row-1][c.column-1]
                    b=cache[sheet.title][c.coordinate].value
                    assert isinstance(a,(int,float)) and isinstance(b,(int,float)) and math.isclose(a,b,abs_tol=1e-7),(f,sheet.title,c.coordinate,a,b)
                    n+=1
        bs,pl=excel.Worksheets(1),excel.Worksheets(2)
        def item(sheet,title,col):
            i=next(i for i,row in enumerate(sheet.UsedRange.Value2,1) if row[0]==title)
            return sheet.Cells(i,col)
        revenue={'银行':'利息收入','证券':'手续费及佣金收入','民非':'捐赠收入','农村':'经营收入'}.get(f.stem[:2],'营业收入')
        revenue={'保险·新准则':'保险服务收入','保险·旧准则':'保费收入'}.get(f.stem,revenue)
        assert item(bs,'平衡差额',3).Value2==0 and item(pl,end,2).Value2==80
        item(pl,revenue,2).Value2=120
        asset=next(i for i,row in enumerate(bs.UsedRange.Value2,1) if row[2]==180 and not bs.Cells(i,3).HasFormula)
        bs.Cells(asset,3).Value2=190
        app.CalculateFullRebuild()
        assert item(bs,'资产合计',3).Value2==190 and item(bs,'平衡差额',3).Value2==10
        assert item(pl,end,2).Value2==100 and item(pl,subtotal,2).Value2==(120 if end=='收支净额' else 100),(f,subtotal)
        for sh in excel.Worksheets:
            assert sh.Evaluate(f'SUMPRODUCT(--ISERROR({sh.UsedRange.Address}))')==0
        print(f.stem,n,'缓存一致，改收入后成果100，改资产后差额10，重算错误0',flush=True)
        return n
    finally:
        excel.Close(False)
try:
    app.Visible=False
    app.EnableEvents=False
    app.DisplayAlerts=False
    print('重算公式总计',sum(check(f) for f in files))
finally:
    app.Quit()
    del app
    gc.collect()
    assert win32event.WaitForSingleObject(handle,10000)==0
    print('已退出',pid)
