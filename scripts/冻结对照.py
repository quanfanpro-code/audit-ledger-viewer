"""仅供开发机生成对照。输入是构造的边界凭证，不代表客户实账。"""
from pathlib import Path
import json, sys, subprocess, hashlib
from decimal import Decimal
import pandas as pd
root=Path(__file__).resolve().parents[1]/"src-tauri"
ref=root/"target/golden-source"
sha="6ba498defca17d933904d15d95cc993f67373b6a"
git=r"C:\Program Files\Git\cmd\git.exe"
assert subprocess.check_output([git,"rev-parse","HEAD"],cwd=ref,text=True).strip()==sha
subprocess.run([git,"diff","--exit-code","HEAD","--","core"],cwd=ref,check=True)
sys.path.insert(0,str(ref))
from core.pipeline.group_processor import process_group,GroupProcessor
from core.pipeline.orchestrator import perform_processing
from core.rules import RULE_PAIRS,CLOSING_ACCOUNTS
out=root/"tests/fixtures/counterpart_golden"
cases=[]
def freeze(label,rows,fix=""):
    frame=pd.DataFrame([list(r)+[""]*(5-len(r)) for r in rows],columns=["一级科目","借方发生额","贷方发生额","客户编码","摘要"])
    frame["原行"]=range(1,len(frame)+1)
    key=("2026-01","记",str(len(cases)+1))
    result,w=process_group((key,frame))
    def norm(r):
        return [int(r["原行"]),r["一级科目"],*[int(round(Decimal(str(r[k]))*10000)) for k in ("借方发生额","贷方发生额")]]
    pairs=[norm(r)+[r["对方科目"],r["匹配类型"]] for r in result]
    print(label,[(p[0],p[4],p[5]) for p in pairs])
    cases.append(dict(label=label,key=key,rows=[norm(r)+["" if pd.isna(r["客户编码"]) else r["客户编码"],r["摘要"]] for r in frame.to_dict("records")],output=pairs,warnings=w,fix=fix))
a,b,c,d="应收账款","主营业务收入","应交税费","银行存款"
freeze("收款",[(d,80,0),(a,0,80)])
freeze("销售",[(a,113,0),(b,0,100),(c,0,13)])
freeze("付款",[("管理费用",70,0),("销售费用",30,0),(d,0,100)])
freeze("同额客户",[(a,80,0,"甲"),(a,80,0,"乙"),(b,0,80,"乙"),(b,0,80,"甲")])
for sign in [1,-1]:
    freeze("交错"+str(sign),[("管理费用",100*sign,0,"","支付办公费"),("库存商品",0,100*sign,"","结转销售成本"),("主营业务成本",100*sign,0,"","结转销售成本"),(d,0,100*sign,"","支付办公费")])
freeze("容差",[(a,.58,0),(b,0,.57)])
freeze("精确",[(a,.58,0),(b,0,.57),(c,0,.01)])
freeze("四位",[(a,10.004,0),(b,0,10),(c,0,.004)],"强制四位精确拆成100000和40，禁止两位抢配")
freeze("损益",[(b,100,0),("本年利润",0,100)])
freeze("年度",[("本年利润",100,0),("利润分配—未分配利润",0,100)])
for x,y in [("结转","调整"),("结转","结转"),("","")]:
    freeze("混合"+x+y,[(b,100,0,"",x),("本年利润",0,100,"",x),("管理费用",10,0,"",y),("销售费用",0,10,"",y)],"费用独立配平，待核，只排除收入100")
frame=pd.DataFrame([("2026-02-01","7","旧业务","甲","1001",100,0),("2026-02-01","7","旧业务","乙","2001",0,100),("2026-07-01","2","[冲销2026.02.01 记-0007号凭证]旧业务","甲","1001",-100,0),("2026-07-01","2","新业务","丙","3001",100,0),("2026-07-01","2","[冲销2026.02.01 记-0007号凭证]旧业务","乙","2001",0,-100),("2026-07-01","2","新业务","丁","4001",0,100)],columns=["会计月","凭证编号","业务说明","一级科目","科目编号","借方发生额","贷方发生额"]).assign(凭证种类="记",原行=range(1,7))
reverse,failed=perform_processing(frame)
assert not failed
search=[]
for n in [20,21]:
    amounts=[10,.004]+[6]*(n-2)
    g=GroupProcessor((("2026-01","记","1"),frame))
    found=g._subset(10.004,[(i,dict(amount_li=int(round(v*10000)),amount=v,amount_int=round(v*100))) for i,v in enumerate(amounts)],0)
    search.append(dict(amounts=[round(v*10000) for v in amounts],old=[i for i,_ in found or []],expected=[0,1]))
data=dict(source=sha,kind="构造边界样本",python=sys.version,scale=10000,old_seconds=300,cases=cases,search=search,reverse_input=frame.to_dict("records"),reverse_output=reverse.to_dict("records"))
out.mkdir(parents=True,exist_ok=True)
def save(path,b):
    if "--核对" in sys.argv:
        frozen=path.read_bytes()
        assert frozen==b or (path.suffix==".json" and json.loads(frozen)==json.loads(b)),path
        print("核对通过",path,hashlib.sha256(frozen).hexdigest())
        return
    with path.open("xb") as f:f.write(b)
    assert path.read_bytes()==b
    print(path,hashlib.sha256(b).hexdigest())
if "--扩展" in sys.argv:
    import ast
    cases.clear()
    for name in ["凭证内分录识别","结转与异常","业务分配"]:
        path=ref/"tests"/("test_"+name+".py")
        tree=ast.parse(path.read_text(encoding="utf-8-sig"))
        for test in tree.body:
            if not isinstance(test,ast.FunctionDef) or not test.name.startswith("test_"): continue
            if test.lineno>{"凭证内分录识别":159,"结转与异常":159,"业务分配":106}[name]: continue
            for node in ast.walk(test):
                if isinstance(node,ast.Call) and isinstance(node.func,ast.Name) and node.func.id=="voucher":
                    args=ast.unparse(node.args[0]) if len(node.args)==1 else ast.unparse(ast.List(elts=node.args,ctx=ast.Load()))
                    try:rows=ast.literal_eval(args.replace("equity","'利润分配'"))
                    except ValueError:continue
                    if not rows or not isinstance(rows[0],tuple):continue
                    freeze(name+str(node.lineno),rows)
    from core.pipeline import 分录判断
    分录判断.SPLIT_TIME_LIMIT_SECONDS=0
    freeze("超时",[("管理费用",100,0,"","支付办公费"),("主营业务成本",100,0,"","结转销售成本"),("库存商品",0,100,"","结转销售成本"),("银行存款",0,100,"","支付办公费")])
    save(out/"extended.json",json.dumps(dict(source=sha,cases=cases),ensure_ascii=False,indent=1).encode())
    sys.exit()
save(out/"LICENSE",(ref/"LICENSE").read_bytes())
for path,value in [(out/"cases.json",data),(root/"src/counterpart/rules.json",dict(source=sha,pairs=sorted(RULE_PAIRS),income=sorted(CLOSING_ACCOUNTS)))]:
    path.parent.mkdir(parents=True,exist_ok=True)
    save(path,json.dumps(value,ensure_ascii=False,indent=1,allow_nan=False).encode())
print(len(CLOSING_ACCOUNTS),len(RULE_PAIRS),search)
