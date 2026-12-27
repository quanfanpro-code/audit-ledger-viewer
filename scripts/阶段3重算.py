from pathlib import Path
import sys, gc, math, json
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
        truth_file=path.with_suffix('.json')
        truth=json.loads(truth_file.read_text(encoding='utf-8')) if truth_file.exists() else []
        if path.stem=='十类':
            assert len(truth)==14,'缺少软件原始取数'
            fees=wb.Worksheets('期间费用分析').UsedRange.Value2
            assert fees[1][2].endswith('内部结构占比') and fees[1][3].endswith('占营业收入')
            assert fees[2][0]=='管理费用' and fees[2][2]==1 and fees[2][3]==1
            parties=wb.Worksheets('往来及集中度分析').UsedRange.Value2
            assert all(not h.endswith('往来余额') for h in parties[1])
            assert parties[1][1].endswith('余额') and parties[1][4].endswith('借方发生额')
            assert parties[1][5].endswith('贷方发生额') and parties[1][7].endswith('增减额')
            same(parties[2][2],.8,'首名余额占比')
        if truth:
            assert [t['title'] for t in truth]==formulas.sheetnames[:-1]
        count=amounts=0
        for t in formulas:
            sh=wb.Worksheets(t.title)
            cells=sh.UsedRange.Value2
            expected=next((v for v in truth if v['title']==t.title),None)
            if expected:
                assert list(cells[1][1:])==expected['headers'],t.title
                assert [r[0] for r in cells[2:]]==expected['names'],t.title
                for i,row in enumerate(expected['values'],3):
                    for j,original in enumerate(row,2):
                        k=(t.title,i,j)
                        same(cache[t.title].cell(i,j).value,original,k)
                        same(cells[i-1][j-1],original,k)
                        if isinstance(original,(int,float)):
                            pct='%' in t.cell(i,j).number_format
                            def display(x):
                                return format(x*100 if pct else x,'.2f' if pct else '.4f')
                            assert display(cells[i-1][j-1])==display(original) or abs(original-cells[i-1][j-1])<1e-12,k
                        amounts+=1
            for row in t.rows:
                for c in row:
                    if c.data_type=='f':
                        assert '#REF!' not in c.value and "计算基准'!B" not in c.value
                        same(cells[c.row-1][c.column-1],cache[t.title][c.coordinate].value,(t.title,c.coordinate,c.value))
                        count+=1
                    elif c.value is not None:
                        same(cells[c.row-1][c.column-1],c.value,(t.title,c.coordinate))
            assert not sh.CircularReference,t.title
        print('工作表、公式、原始数据核对格数',len(formulas.sheetnames),count,amounts)
        assert count
        def line(s,name):
            return next(i for i,r in enumerate(s.UsedRange.Value2,1) if r[0] and name in str(r[0]))
        def cell(sh,key,col=2):
            return sh.Cells(next(i for i,r in enumerate(sh.UsedRange.Value2,1) if r[0]==key),col)
        if path.stem in ('结构整表','结构选区','结构搜索','十类'):
            assert path.stem=='十类' or formulas.sheetnames==['资产结构','计算基准']
            s=wb.Worksheets('资产结构')
            full=path.stem in ('结构整表','十类')
            assert ('局部导出' not in s.Cells(1,1).Value2)==full
            assert '流动资产合计' in s.Cells(1,1).Value2
            assert not any(r[0]=='商誉' for r in s.UsedRange.Value2)
            same(cell(s,'存货',7).Value2,.2,'存货原占比')
            cell(s,'存货',4).Value2=1500000
            app.CalculateFull()
            ratio=1500000/(6300000 if full else 6000000)
            same(cell(s,'存货',7).Value2,ratio,'存货占比')
            same(cell(s,'存货',8).Value2,(ratio-.2)*100,'百分点')
            same(cell(s,'存货',3).Value2,.2,'上年不变')
            if full:
                for key,v in [('资产合计',10300000),('流动资产合计',6300000),('非流动资产合计',4000000)]:
                    same(cell(s,key,4).Value2,v,key)
                cell(s,'固定资产',4).Value2=900000
                app.CalculateFull()
                same(cell(s,'非流动资产合计',4).Value2,4100000,'非流动')
                same(cell(s,'资产合计',4).Value2,10400000,'总额')
                same(cell(s,'存货',7).Value2,ratio,'流动分母不变')
            else:
                assert "计算基准" in cell(s,'存货',7).Formula
            print('结构分母、分类、占比及百分点通过')
        if path.stem=='混合列报':
            s=wb.Worksheets('损益结构')
            base=wb.Worksheets('计算基准')
            for code,value,exp in [('660301',-15,[15,-30,15,100,115,85,85]),('660302',40,[15,-40,25,100,115,75,75])]:
                base.Cells(line(base,'科目:'+code),3).Value2=value
                app.CalculateFull()
                for k,v in zip(['投资类别','筹资类别','财务费用','经营利润','经营及投资利润','持续经营利润','净利润'],exp):
                    same(cell(s,k).Value2,v,k)
                same(cell(s,'其中：利息收入').Value2,exp[0],'投资分项')
                same(cell(s,'其中：利息费用').Value2,-exp[1],'筹资分项')
            print('同一项目投资与筹资归属独立重算通过')
        if path.stem=='边界':
            s=wb.Worksheets('资产结构')
            same(cell(s,'存货',3).Value2,-1,'负分母')
            same(cell(s,'存货',7).Value2,None,'零分母')
            same(cell(s,'货币资金',9).Value2,'1234567890123.4567','超长原值')
            same(cell(s,'资产合计',9).Value2,'1234567890223.4567','超长合计')
            assert not cell(s,'资产合计',9).HasFormula
            print('负分母、零分母、长金额保护通过')
        if path.stem=='缺依据':
            s=wb.Worksheets('资产结构')
            same(cell(s,'资产合计').Value2,'缺依据','缺数合计')
            same(cell(s,'存货',3).Value2,'缺依据','缺数占比')
        if path.stem=='十类':
            assert len(formulas.sheetnames)==15
            assert formulas.sheetnames[:5]==['资产结构','负债结构','权益结构','资本结构','损益结构']
            b=wb.Worksheets('计算基准')
            assert b.Cells(line(b,'资产结构 · 当前选择'),2).Value2=='流动资产合计'
            capital=wb.Worksheets('资本结构')
            for sheet,item,value,debt,equity in [('负债结构','应付账款',2000000,2000000,9000000),('权益结构','实收资本',10600000,2000000,10000000)]:
                cell(wb.Worksheets(sheet),item,4).Value2=value
                app.CalculateFull()
                for k,v in [('负债合计',debt),('权益合计',equity),('负债和权益合计',debt+equity)]:
                    same(cell(capital,k,4).Value2,v,k)
                    same(cell(capital,k,7).Value2,v/(debt+equity),k)
                same(cell(capital,'负债合计',8).Value2,(debt/(debt+equity)-.1)*100,'跨表百分点')
            print('负债、权益跨页联动资本结构通过')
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
        required='十类 局部 整表 报表 月间重分类 余额 结构整表 结构选区 结构搜索 混合列报 边界 缺依据'.split()
        assert set(required)<={p.stem for p in paths},'缺少验收工作簿'
        for path in paths:
            check(app,path.resolve())
    finally:
        app.Quit()
        del app
        gc.collect()
    assert win32event.WaitForSingleObject(handle,10000)==0
    print('验证实例已退出',pid)

run()
