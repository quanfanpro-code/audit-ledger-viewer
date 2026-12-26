from pathlib import Path
import re,sqlite3,sys
root=Path(__file__).resolve().parents[1]
logs=[root/'docs'/'验收记录'/f'阶段4交付对照{label}.log' for label in ('低1','自动1','自动2','低2')]
db=sqlite3.connect(':memory:',uri=True)
for i,log in enumerate(logs):
    text=log.read_text(encoding='utf-16')
    assert 'test result: ok. 1 passed' in text
    f=root/'src-tauri'/re.search(r'文件 (target/.*?\.auditbook)',text)[1]
    db.execute(f'ATTACH ? AS r{i}',(f.as_uri()+'?mode=ro',))
    print(log.stem,f,flush=True)
for table,expected in [('entries',1000000),('flows',48),('allocation',500000)]:
    for i in range(4):
        assert db.execute(f'SELECT COUNT(*) FROM r{i}.{table}').fetchone()==(expected,)
    cols=[x[1] for x in db.execute(f'pragma r0.table_info({table})')]
    # 以原行键核对所有列，包括空值、方向、金额、来源行和拆分说明。
    diffs=' OR '.join('a.'+k+' IS NOT b.'+k for k in cols)
    for i in range(1,4):
        n=db.execute(f'SELECT count(*) FROM r0.{table} a LEFT JOIN r{i}.{table} b ON a.rowid=b.rowid WHERE b.rowid IS NULL OR {diffs}').fetchone()[0]
        assert n==0,(table,i,n)
        print(table,expected,len(cols),'列，对照',logs[i].stem,'差异',n,flush=True)
db.close()
