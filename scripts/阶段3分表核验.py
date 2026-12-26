from pathlib import Path
from zipfile import ZipFile
import re,sys
folder=Path(sys.argv[1])
for path in sorted(folder.glob('*.xlsx')):
    total=0
    big=path.stem=='分表'
    limits=[1048574,1048574,402852] if big else [int(path.stem.split('-')[1])]
    with ZipFile(path) as z:
        files=[s for s in z.namelist() if re.fullmatch('xl/worksheets/sheet[0-9]+.xml',s)]
        assert len(files)==len(limits)
        for i,file in enumerate(files):
            xml=z.read(file)
            assert xml.count(b'<row ')==limits[i]+2
            assert xml.count(b'<f>')==2 and xml.count(b'<f>SUM(')==2
            top=xml.split(b'</row>',2)[1]
            cached=list(map(int,re.findall(b'<v>([0-9]+)</v>',top)))
            assert len(cached)==2
            if big:
                sums=[0,0]
                for m in re.finditer(rb'<t>[^<]*-([0-9]+)</t></is></c><c r="([BC])[0-9]+" s="2"><v>([0-9]+)</v>',xml):
                    no,side,val=m.groups()
                    n=total//2%250000
                    assert int(no)==n and side==[b'B',b'C'][total%2] and int(val)==n%10000+1,total
                    sums[total%2]+=int(val)
                    total+=1
                assert total==sum(limits[:i+1]) and sums==cached
            print(path.name,i+1,limits[i],cached)
assert len(list(folder.glob('*.xlsx')))==13
