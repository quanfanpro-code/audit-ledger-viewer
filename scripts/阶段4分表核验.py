from pathlib import Path
from zipfile import ZipFile
import csv,re,sys
src=Path(sys.argv[1])
total=0
sums=[0,0]
with src.with_suffix('.csv').open(encoding='utf-8-sig',newline='') as f:
    reader=csv.reader(f)
    header=next(reader)
    assert len(header)==23,header
    for i,row in enumerate(reader):
        y,k=divmod(i,500000)
        n=k//2
        m=1+n*12//250000
        assert len(row)==23 and row[0]==f'{2017+y}-{m:02}-01' and row[1]==f'记-{n:07}',(i,row)
        assert row[2]==['001','6001'][i%2] and row[10]==f'{2017+y}{m:02}' and int(row[19])==k+2,(i,row)
        assert row[6+i%2]==f'{n%10000+1}.00' and row[7-i%2]=='',(i,row)
        sums[i%2]+=n%10000+1
        total+=1
assert total==5000000 and sums==[12501250000]*2
print('CSV 逐行通过',total,sums,flush=True)
total=0
with ZipFile(src.with_suffix('.xlsx')) as z:
    files=[s for s in z.namelist() if re.fullmatch('xl/worksheets/sheet[0-9]+.xml',s)]
    assert len(files)==5
    for i,file in enumerate(files):
        xml=z.read(file)
        count=min(5000000-total,1048574)
        assert xml.count(b'<row ')==count+2
        assert xml.count(b'<f>')==2 and xml.count(b'<f>SUM(')==2
        top=xml.split(b'</row>',2)[1]
        cached=list(map(int,re.findall(b'<v>([0-9]+)</v>',top)))
        expected=total+count
        calc=[0,0]
        for match in re.finditer(rb'<t>[^<]*-([0-9]+)</t></is></c><c r="([BC])[0-9]+" s="2"><v>([0-9]+)</v>',xml):
            no,side,val=match.groups()
            n=total//2%250000
            assert int(no)==n and side==[b'B',b'C'][total%2] and int(val)==n%10000+1,total
            calc[total%2]+=int(val)
            total+=1
        assert total==expected and calc==cached
        print('XLSX 表',i+1,count,cached,flush=True)
assert total==5000000
