pub mod formula;
#[path = "导入映射.rs"]
pub mod 导入映射;
#[cfg(test)]
pub fn workbook(a: &Value) -> Result<Vec<u8>> {
    crate::analysis::excel::legacy(a)
}
use crate::{
    closing::root,
    db::{
        self,
        audit::sets,
        balance,
        query::{money, Query},
    },
    importer::parse::amount,
    reclass,
};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};
pub static VERSIONS: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("versions.json")).unwrap());
pub const SUBTOTALS: &[(&str, &[(&str, i64)])] = &[
    (
        "经营收益",
        &[
            ("经营收入", 1),
            ("发包及上交收入", 1),
            ("投资收益", 1),
            ("补助收入", 1),
            ("经营支出", -1),
            ("税金及附加", -1),
            ("管理费用", -1),
        ],
    ),
    (
        "收益总额",
        &[
            ("经营收益", 1),
            ("其他收入", 1),
            ("公益支出", -1),
            ("其他支出", -1),
        ],
    ),
    (
        "净资产变动额",
        &[
            ("收支净额", 1),
            ("限定性净资产·内部转换", 1),
            ("非限定性净资产·内部转换", 1),
            ("限定性净资产·以前年度净资产调整", 1),
            ("非限定性净资产·以前年度净资产调整", 1),
            ("限定性净资产·其他直接变动", 1),
            ("非限定性净资产·其他直接变动", 1),
        ],
    ),
    (
        "已赚保费",
        &[
            ("保费收入", 1),
            ("分保费收入", 1),
            ("分出保费", -1),
            ("提取未到期责任准备金", -1),
        ],
    ),
    (
        "保险服务业绩",
        &[
            ("保险服务收入", 1),
            ("保险服务费用", -1),
            ("保险合同赔付和费用", -1),
            ("亏损保险合同损益", 1),
            ("分出保费的分摊", -1),
            ("摊回保险服务费用", 1),
        ],
    ),
];
pub fn validate(version: &str, year: i64) -> Result<()> {
    let t = &VERSIONS[version];
    ensure!(
        t.is_array()
            && year >= t[0].as_i64().unwrap()
            && year <= 9999
            && t[1].as_i64().is_none_or(|end| year <= end),
        "制度或年度不适用，政府双轨不在范围内"
    );
    Ok(())
}
pub fn val(s: &str) -> Result<i64> {
    Ok(amount(s)?.unwrap_or(0))
}
pub fn signed(r: &[String], i: usize) -> Result<Option<i64>> {
    Ok(amount(&r[i + 1])?.map(|n| if r[i] == "贷" { -n } else { n }))
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Rule {
    pub item: String,
    pub side: i64,
    pub show: i64,
    pub add: i64,
    pub kind: String,
}
impl Rule {
    pub fn new(item: &str, kind: &str) -> Self {
        let credit = matches!(kind, "负债" | "权益" | "收入" | "其中收入");
        let loss = matches!(item, "信用减值损失" | "资产减值损失" | "亏损保险合同损益");
        Self {
            item: item.into(),
            kind: kind.into(),
            side: if credit { -1 } else { 1 },
            show: if loss { -1 } else { 1 },
            add: if kind == "收入" || loss {
                1
            } else if kind == "费用" {
                -1
            } else {
                0
            },
        }
    }
    pub fn profit(&self) -> bool {
        matches!(self.kind.as_str(), "收入" | "费用")
    }
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub maps: BTreeMap<String, Rule>,
    // 新设置同时记录科目全名，避免沿用到同码异名的科目。旧账套没有此字段。
    pub map_names: BTreeMap<String, String>,
    pub forms: BTreeMap<String, String>,
    pub groups: Vec<reclass::Group>,
    pub enabled: bool,
    pub disclosures: BTreeMap<String, String>,
}
impl Settings {
    fn check_name(&mut self, code: &str, name: &str) {
        if self.map_names.get(code).is_some_and(|n| n != name) {
            self.maps.remove(code);
            self.map_names.remove(code);
        }
    }
}
pub type Totals = BTreeMap<String, i64>;
pub type Catalog = BTreeMap<String, Rule>;
fn balance_sections(v: &str) -> [(&'static str, &'static str); 5] {
    let t = &VERSIONS[v];
    let equity = match t[2].as_str().unwrap() {
        "民非" => "限定性净资产 非限定性净资产",
        "农集" => "资本 公积公益金 未分配收益",
        _ => {
            "实收资本 资本公积 其他权益工具 其他综合收益 专项储备 盈余公积 未分配利润 一般风险准备"
        }
    };
    [
 ("资产","货币资金 应收票据 应收账款 应收款项融资 预付款项 其他应收款 存货 其他流动资产 一年内到期的非流动资产 交易性金融资产 长期应收款 长期股权投资 投资性房地产 固定资产 在建工程 工程物资 无形资产 开发支出 商誉 长期待摊费用 递延所得税资产 其他非流动资产 买入返售金融资产"),
 ("负债","短期借款 应付票据 应付账款 预收账款 应付职工薪酬 应交税费 其他应付款 一年内到期的非流动负债 其他流动负债 长期借款 应付债券 长期应付款 预计负债 递延收益 递延所得税负债 其他非流动负债 卖出回购金融资产款"),
 ("资产",t[4].as_str().unwrap()),("负债",t[5].as_str().unwrap()),("权益",equity)]
}
fn catalog(v: &str) -> Catalog {
    let t = &VERSIONS[v];
    let mut m = Catalog::new();
    for (kind, names) in balance_sections(v) {
        for n in names.split_whitespace() {
            m.insert(n.into(), Rule::new(n, kind));
        }
    }
    let common = if t[2] == "农集" || t[2] == "民非" {
        ""
    } else {
        "营业收入 营业成本 税金及附加 销售费用 管理费用 研发费用 财务费用 其他收益 投资收益 公允价值变动收益 资产减值损失 营业外收入 营业外支出 所得税费用 汇兑损益 勘探费用 净敞口套期损益 套期损益"
    };
    for n in common
        .split_whitespace()
        .chain(t[6].as_str().unwrap().split_whitespace())
    {
        let k = if n.ends_with("收入")
            || n.ends_with("收益")
            || n.ends_with("损益") && !n.starts_with("亏损")
            || n.starts_with("摊回")
        {
            "收入"
        } else {
            "费用"
        };
        let mut rule = Rule::new(n, k);
        if t[2] == "民非" && n == "资产减值损失" {
            rule.show = 1;
            rule.add = -1;
        }
        m.insert(n.into(), rule);
    }
    m
}
pub fn allowance(s: &str) -> bool {
    !matches!(
        root(s),
        "信用减值损失" | "资产减值损失" | "管理费用" | "营业外支出" | "营业外收入"
    ) && (s.contains("坏账准备")
        || s.contains("坏帐准备")
        || s.ends_with("坏账")
        || s.ends_with("坏帐")
        || s.contains("合同资产减值准备"))
}

fn contra_asset(name: &str) -> Option<&'static str> {
    Some(match name {
        "固定资产累计折旧" => "固定资产",
        "无形资产累计摊销" => "无形资产",
        "投资性房地产累计折旧" | "投资性房地产累计摊销" | "投资性房地产减值准备" => {
            "投资性房地产"
        }
        "在建工程减值准备" => "在建工程",
        "工程物资减值准备" => "工程物资",
        "生产性生物资产累计折旧" | "生产性生物资产减值准备" => {
            "生产性生物资产"
        }
        "长期股权投资减值准备" => "长期股权投资",
        "商誉减值准备" => "商誉",
        "债权投资减值准备" => "债权投资",
        "持有至到期投资减值准备" => "持有至到期投资",
        "可供出售金融资产减值准备" => "可供出售金融资产",
        "商品进销差价" | "材料成本差异" => "存货",
        _ => return None,
    })
}

fn default_rule(m: &Catalog, s: &str, v: &str) -> Option<Rule> {
    if allowance(s) {
        // 只抵减明细明确指向的资产。不能用科目编码猜测准备归属。
        let s = s
            .replace('帐', "账")
            .replace("其它应收", "其他应收")
            .replace("其他应收账款", "其他应收款");
        let mut targets = [
            "其他应收款",
            "应收账款",
            "应收票据",
            "长期应收款",
            "应收款项融资",
            "合同资产",
            "预付款项",
            "应收股利",
            "应收利息",
        ]
        .into_iter()
        .filter(|k| match *k {
            "其他应收款" => s.contains("其他应收"),
            "预付款项" => s.contains("预付款项") || s.contains("预付账款"),
            _ => s.contains(k),
        });
        let target = targets.next()?;
        if targets.next().is_some() {
            return None;
        }
        return m
            .get(match target {
                "应收股利" | "应收利息" if !m.contains_key(target) => "其他应收款",
                _ => target,
            })
            .cloned();
    }
    let n = root(s);
    let name = match n {
        "银行存款" | "库存现金" | "现金" | "其他货币资金" => "货币资金",
        "预付账款" => "预付款项",
        "应付股利" if m.contains_key("应付利润") => "应付利润",
        "应付利息" | "应付股利" if !m.contains_key(n) && v.starts_with("一般企业") => {
            "其他应付款"
        }
        "合同履约成本"
        | "合同履约成本减值准备"
        | "低值易耗品"
        | "包装物"
        | "在途物资"
        | "委托加工物资" => "存货",
        "营业税金及附加" if !m.contains_key(n) => "税金及附加",
        "应收股利" if matches!(v, "一般企业·新准则" | "一般企业·2026列报") => {
            "其他应收款"
        }
        "应收利息"
            if matches!(v, "一般企业·新准则" | "一般企业·2026列报")
                && s.contains("已到期")
                && !s.contains("未到期") =>
        {
            "其他应收款"
        }
        "应收款" if !m.contains_key(n) => "应收账款",
        "使用权资产累计折旧" | "使用权资产减值准备" => "使用权资产",
        "研发支出" if s.contains("资本化") && !s.contains("费用化") => "开发支出",
        "研发支出" if s.contains("费用化") && !s.contains("资本化") => "研发费用",
        "库存商品" | "原材料" | "周转材料" | "生产成本" | "在产品" | "存货跌价准备"
        | "材料采购" | "发出商品" | "生产" | "制造费用" | "劳务成本" => "存货",
        "累计折旧" | "固定资产减值准备" | "固定资产清理" => "固定资产",
        "累计摊销" | "无形资产减值准备" => "无形资产",
        "利润分配" | "本年利润" => "未分配利润",
        "本年收益" | "收益分配" => "未分配收益",
        "以前年度损益调整" if !v.starts_with("小企业") => return None,
        "保险业务收入" if v == "保险·旧准则" => "保费收入",
        "主营业务收入" | "其他业务收入" | "收入" => "营业收入",
        "主营业务成本" | "其他业务成本" | "其他业务支出" => "营业成本",
        "营业费用" => "销售费用",
        "所得税" => "所得税费用",
        "主营业务税金及附加" => "税金及附加",
        "资产处置损益" => "资产处置收益",
        "公允价值变动损益" => "公允价值变动收益",
        "股本" => "实收资本",
        "以前年度损益调整" if v.starts_with("小企业") => "管理费用",
        "利息收入" | "利息费用" if !m.contains_key(n) => "财务费用",
        "以前年度净资产调整" if v.starts_with("民非·2026") => {
            if restricted(s) {
                "限定性净资产"
            } else {
                "非限定性净资产"
            }
        }
        _ => contra_asset(n).unwrap_or(n),
    };
    m.get(name).cloned()
}
fn restricted(s: &str) -> bool {
    s.contains("限定性") && !s.contains("非限定性")
}
fn by_code(m: &Catalog, code: &str, v: &str) -> Option<Rule> {
    if v.starts_with("民非") || v.starts_with("农村") {
        return None;
    }
    let root = code.get(..4)?;
    if code != root && !balance::is_child_code(root, code) {
        return None;
    }
    let n = match root {
        "1001" | "1002" | "1012" => "货币资金",
        "1121" => "应收票据",
        "1122" => "应收账款",
        "1123" => "预付款项",
        "1221" => "其他应收款",
        "1401" | "1402" | "1403" | "1405" | "1406" | "1408" => "存货",
        "1601" | "1602" => "固定资产",
        "1701" | "1702" => "无形资产",
        "2001" => "短期借款",
        "2201" => "应付票据",
        "2202" => "应付账款",
        "2203" => "预收账款",
        "2211" => "应付职工薪酬",
        "2221" => "应交税费",
        "2231" => return default_rule(m, "应付利息", v),
        "2232" => return default_rule(m, "应付股利", v),
        "2241" => "其他应付款",
        "2501" => "长期借款",
        "4001" => "实收资本",
        "4002" => "资本公积",
        "4101" => "盈余公积",
        "4103" | "4104" => "未分配利润",
        "5001" | "5101" | "5201" if !v.starts_with("小企业") => "存货",
        "6001" | "6051" => "营业收入",
        "6401" | "6402" => "营业成本",
        "6601" => "销售费用",
        "6602" => "管理费用",
        "6603" => "财务费用",
        "6801" => "所得税费用",
        _ => return None,
    };
    m.get(n).cloned()
}
fn balance_class(cat: &Catalog, code: &str, name: &str, v: &str) -> Option<&'static str> {
    let n = root(name);
    if allowance(name)
        || n.ends_with("资产")
        || n.starts_with("应收")
        || matches!(n, "服务成本" | "待处理财产损溢") && v.starts_with("一般企业")
    {
        return Some("资产");
    }
    if n.ends_with("负债") || n.starts_with("应付") {
        return Some("负债");
    }
    if n.ends_with("权益") {
        return Some("权益");
    }
    match default_rule(cat, name, v)
        .or_else(|| by_code(cat, code, v))?
        .kind
        .as_str()
    {
        "资产" => Some("资产"),
        "负债" => Some("负债"),
        "权益" => Some("权益"),
        _ => None,
    }
}
fn is_balance_only(cat: &Catalog, code: &str, name: &str, v: &str) -> bool {
    if name.contains("损益")
        || name.contains("研发支出")
        || name.contains("费用化")
        || crate::closing::income(name)
    {
        return false;
    }
    if by_code(cat, code, v).is_some_and(|r| matches!(r.kind.as_str(), "资产" | "负债" | "权益"))
    {
        return true;
    }
    match code.as_bytes().first() {
        Some(b'1'..=b'3') => true,
        Some(b'4') => !v.starts_with("民非"),
        Some(b'5') => !v.starts_with("小企业") && !v.starts_with("民非") && !v.starts_with("农村"),
        _ => false,
    }
}
fn infer_by_code(code: &str, name: &str) -> bool {
    if allowance(name)
        || matches!(root(name), "内部往来" | "应收利息" | "应收股利")
        || contra_asset(root(name)).is_some()
        || matches!(
            root(name),
            "合同履约成本"
                | "合同履约成本减值准备"
                | "合同取得成本"
                | "合同取得成本减值准备"
                | "研发支出"
                | "使用权资产累计折旧"
                | "使用权资产减值准备"
        )
    {
        return false;
    }
    name.is_empty()
        || name == code
        || code.len() > 4
            && !crate::closing::income(name)
            && !crate::closing::equity(name)
            && !name.contains("以前年度")
}
fn resolve(cat: &Catalog, cfg: &Settings, v: &str, code: &str, name: &str) -> (Option<Rule>, bool) {
    if name.split('/').any(|part| part == balance::NAME_CONFLICT) {
        return (None, false);
    }
    if let Some(rule) = cfg
        .maps
        .get(code)
        .filter(|_| cfg.map_names.get(code).is_none_or(|saved| saved == name))
        .cloned()
        .or_else(|| default_rule(cat, name, v))
    {
        return (Some(rule), false);
    }
    let class = balance_class(cat, code, name, v);
    let guess = infer_by_code(code, name)
        .then(|| by_code(cat, code, v))
        .flatten()
        .filter(|rule| class.is_none_or(|k| k == rule.kind));
    let inferred = guess.is_some();
    (guess, inferred)
}

fn version_for(y: i64, saved: &str) -> &str {
    if !saved.is_empty() {
        saved
    } else if y >= 2017 {
        "一般企业·新准则"
    } else {
        "一般企业·旧准则"
    }
}

static COMMON: LazyLock<Catalog> = LazyLock::new(|| catalog("一般企业·新准则"));
pub(crate) fn profit_rule(name: &str) -> Option<Rule> {
    default_rule(&COMMON, name, "一般企业·新准则").filter(Rule::profit)
}
pub fn profit_account(code: &str, name: &str) -> bool {
    if crate::closing::income(name) {
        return true;
    }
    if let Some(rule) = default_rule(&COMMON, name, "一般企业·新准则") {
        return rule.profit();
    }
    infer_by_code(code, name)
        && by_code(&COMMON, code, "一般企业·新准则").is_some_and(|r| r.profit())
}
pub fn config(c: &Connection, y: i64, v: &str) -> Result<Settings> {
    let key = format!("表样:{v}:");
    let s = db::setting(c, &format!("{key}{y}"))?;
    if !s.is_empty() {
        return Ok(serde_json::from_str(&s)?);
    }
    let previous: Option<String> = c.query_row(
        "SELECT max(key) FROM config WHERE key LIKE ? AND key<?",
        rusqlite::params![format!("{key}%"), format!("{key}{y}")],
        |r| r.get(0),
    )?;
    let mut cfg = Settings {
        groups: reclass::defaults(),
        ..Default::default()
    };
    if let Some(p) = previous {
        let raw = db::setting(c, &p)?;
        // 就地修改只属于目标年，未建表样的后续年度仍沿用修改前的设置。
        let frozen = db::setting(c, &format!("沿用:{p}"))?;
        let old: Settings = serde_json::from_str(if frozen.is_empty() { &raw } else { &frozen })?;
        cfg.maps = old.maps;
        cfg.map_names = old.map_names;
        cfg.forms = old.forms;
        cfg.groups = old.groups;
        cfg.disclosures = old.disclosures
    }
    Ok(cfg)
}
pub(crate) fn put(t: &mut Totals, key: &str, n: i64) -> Result<()> {
    let v = t.entry(key.into()).or_default();
    *v = v.checked_add(n).context("汇总金额超限")?;
    Ok(())
}
fn displayed(n: i64) -> String {
    money(n)
}
pub fn current(k: &str) -> bool {
    matches!(
        k,
        "货币资金"
            | "应收票据"
            | "应收账款"
            | "应收款项融资"
            | "预付款项"
            | "其他应收款"
            | "存货"
            | "其他流动资产"
            | "一年内到期的非流动资产"
            | "交易性金融资产"
            | "合同资产"
            | "短期投资"
            | "应收利息"
            | "应收股利"
            | "应付利息"
            | "应付股利"
            | "应付利润"
            | "持有待售资产"
            | "持有待售负债"
            | "交易性金融负债"
            | "衍生金融资产"
            | "衍生金融负债"
            | "买入返售金融资产"
            | "短期借款"
            | "应付票据"
            | "应付账款"
            | "预收账款"
            | "应付职工薪酬"
            | "应交税费"
            | "其他应付款"
            | "一年内到期的非流动负债"
            | "其他流动负债"
            | "合同负债"
            | "卖出回购金融资产款"
    )
}
fn category_totals(t: &mut Totals, m: &Catalog) -> Result<()> {
    for k in ["资产", "负债", "权益"] {
        let n = t
            .iter()
            .filter(|(item, _)| m.get(*item).is_some_and(|r| r.kind == k))
            .map(|(_, n)| *n as i128)
            .sum::<i128>();
        let n = n + i128::from(get(t, &format!("待分配{k}")));
        t.insert(format!("{k}合计"), n.try_into().context("合计金额超限")?);
    }
    t.insert(
        "平衡差额".into(),
        i64::try_from(
            i128::from(t["资产合计"]) - i128::from(t["负债合计"]) - i128::from(t["权益合计"]),
        )
        .context("平衡差额超限")?,
    );
    Ok(())
}
fn get(t: &Totals, k: &str) -> i64 {
    t.get(k).copied().unwrap_or(0)
}
// 只有分月序时账齐全、累计借贷各自核平且本区间无分录时，才能确认该损益科目零发生。
// 累计表只作核对依据，不能把以后的余额或发生额带回本月。
fn verified_idle(c: &Connection, from: i64, to: i64) -> Result<Vec<Vec<String>>> {
    let year = from / 100 * 100;
    if from == year + 1 && to == year + 12 {
        return Ok(vec![]);
    }
    let stop = year + 12;
    let end = if to == stop { year + 99 } else { to };
    sets(c,&format!("WITH control AS (
        SELECT max(p) p FROM entries WHERE k='B' AND p BETWEEN {to} AND {stop}
          AND firstp={year}+1 AND p>firstp AND cover>=0
    ), actual AS (
        SELECT code,sum(ifnull(dr,0)) d,sum(ifnull(cr,0)) t FROM flows
        WHERE p BETWEEN {year}+1 AND (SELECT p FROM control) GROUP BY code
        HAVING max(p BETWEEN {from} AND {end})=0
    )
    SELECT b.code,b.name,b.src,b.line FROM entries b JOIN actual a ON a.code=b.code
    WHERE b.k='B' AND b.p=(SELECT p FROM control) AND b.firstp={year}+1 AND b.cover>=0
      AND b.included='[]' AND b.cover<=b.p AND (b.dr IS NOT NULL OR b.cr IS NOT NULL)
      AND a.d=ifnull(b.dr,0) AND a.t=ifnull(b.cr,0)
      AND NOT EXISTS(SELECT 1 FROM flows WHERE p BETWEEN {stop}+1 AND {year}+99)
      AND NOT EXISTS(SELECT 1 FROM entries x WHERE x.k='B' AND x.p=b.p AND ((x.row_role IS NOT NULL AND x.parent_code=b.code AND x.firstp=b.firstp AND x.rawp=b.rawp) OR (x.row_role IS NULL AND x.code>b.code AND x.code<b.code||char(1114111) AND is_child_code(b.code,x.code))))"))
}
// 上级不再参与加总，但仍是独立的控制数。逐层核对，避免两边同时漏行而仍然平衡。
fn check_children(directory:&balance::Paths,rows: &[Vec<String>], warnings: &mut BTreeSet<String>) -> Result<()> {
    let seen=rows.iter().enumerate().map(|(i,r)|(r[0].as_str(),i)).collect::<BTreeMap<_,_>>();
    let mut totals = BTreeMap::<usize, [Option<i128>; 4]>::new();
    let amounts = |r: &[String]| -> Result<_> {
        Ok([signed(r, 4)?, amount(&r[6])?, amount(&r[7])?, signed(r, 8)?])
    };
    for r in rows {
        if let Some(j) = balance::path_for(directory,&r[0]).into_iter()
            .rev()
            .find_map(|s| seen.get(s).copied())
        {
            let t = totals.entry(j).or_insert([Some(0); 4]);
            for (sum, n) in t.iter_mut().zip(amounts(r)?) {
                *sum = sum.zip(n).map(|(x, y)| x + i128::from(y));
            }
        }

    }
    for (j, sums) in totals {
        let r = &rows[j];
        for ((label, total), n) in ["期初", "借方", "贷方", "期末"]
            .into_iter()
            .zip(sums)
            .zip(amounts(r)?)
        {
            if let Some((sum, n)) = total.zip(n) {
                let diff = i128::from(n) - sum;
                if diff != 0 {
                    warnings.insert(format!(
                        "{} {label}与下级合计差 {}，按明细列示，请核对漏行或上级直接记账",
                        r[0],
                        money(diff.try_into()?)
                    ));
                }
            }
        }
    }
    Ok(())
}
pub fn run(c: &mut Connection, a: &Value) -> Result<Value> {
    let tx = c.savepoint()?;
    let r = run_inner(&tx, a)?;
    tx.commit()?;
    Ok(r)
}
struct MonthlyProfit {
    period: i64,
    row: Vec<String>,
    rule: Rule,
    net: i64,
    removed: i64,
    pending: i64,
}

// 改名科目只有分月证据与区间借贷两边均相符时才可拆列，时点余额仍只取一次。
fn split_profit(
    c: &Connection,
    q: &Query,
    row: &[String],
    paths: &BTreeMap<i64, String>,
    cat: &Catalog,
    cfg: &Settings,
    v: &str,
) -> Result<Option<Vec<MonthlyProfit>>> {
    let code = &row[0];
    let end = if q.to % 100 == 12 { q.to + 87 } else { q.to };
    let mut stmt = c.prepare_cached("SELECT min(e.p,e.p/100*100+12) m, min(e.name),max(e.name),
        sum(ifnull(z.amt,0)),sum(CASE WHEN z.why LIKE '%待核%' THEN ifnull(e.dr,0)-ifnull(e.cr,0) ELSE 0 END)
        FROM entries e LEFT JOIN closing z ON z.id=e.id WHERE e.k IN ('B','J') AND e.code=? AND e.p BETWEEN ? AND ?
        AND (e.k='J' OR e.cover>=0) GROUP BY m ORDER BY m")?;
    let mut rows = stmt.query(rusqlite::params![code, q.from, end])?;
    let mut out = vec![];
    let mut totals = (0i128, 0i128);
    while let Some(r) = rows.next()? {
        let p = r.get(0)?;
        if r.get::<_, String>(1)? != r.get::<_, String>(2)? {
            return Ok(None);
        }
        let month = Query {
            from: p,
            to: p,
            code: code.clone(),
            exact_code: true,
            ..q.clone()
        };
        let Some(mut line) = balance::build(c, &month, false)?.rows.pop() else {
            return Ok(None);
        };
        let Some(path) = paths.get(&p) else {
            return Ok(None);
        };
        line[1] = path.clone();
        let (Some(d), Some(t)) = (amount(&line[6])?, amount(&line[7])?) else {
            return Ok(None);
        };
        let (Some(rule), false) = resolve(cat, cfg, v, code, &line[1]) else {
            return Ok(None);
        };
        if !rule.profit() || line[13].contains("账表发生额不符") {
            return Ok(None);
        }
        totals.0 += i128::from(d);
        totals.1 += i128::from(t);
        out.push(MonthlyProfit {
            period: p,
            row: line,
            rule,
            net: d.checked_sub(t).context("分月发生额超限")?,
            removed: r.get(3)?,
            pending: r.get(4)?,
        });
    }
    Ok(
        (!out.is_empty() && totals == (i128::from(val(&row[6])?), i128::from(val(&row[7])?)))
            .then_some(out),
    )
}

fn run_inner(c: &Connection, a: &Value) -> Result<Value> {
    let from = a["from"].as_i64().context("缺少起始月份")?;
    let to = a["to"].as_i64().context("缺少截止月份")?;
    let y = from / 100;
    ensure!(
        from <= to && to / 100 == y && (1..=12).contains(&(from % 100)) && to % 100 <= 12,
        "报表请选择同一年度内有效月份"
    );
    let saved = db::setting(c, &format!("制度:{y}"))?;
    let v = a["version"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| version_for(y, &saved));
    validate(v, y)?;

    if a["readOnly"] != true
        && (a["save"] == true || a["edits"].is_array() || a["settings"].is_object())
    {
        let rev = revision(c, y, v)?;
        ensure!(
            a.get("baseRev").is_none() || a["baseRev"] == rev,
            "报表设置冲突，映射已变化，请重新预览"
        );
        if a["save"] == true || a["edits"].is_array() {
            db::put(c, &format!("修订:{v}:{y}"), rev.as_str().unwrap())?;
        }
    }
    let cfg: Settings = if a["settings"].is_object() {
        serde_json::from_value(a["settings"].clone())?
    } else {
        config(c, y, v)?
    };
    let mut cfg = cfg;
    if let Some(on) = a["reclass"].as_bool() {
        cfg.enabled = on;
    }
    let cat = catalog(v);
    let nonprofit = v.starts_with("民非");
    let farm = v.starts_with("农村");
    let retained = if farm {
        "未分配收益"
    } else {
        "未分配利润"
    };
    let profit = if farm {
        "本年净收益"
    } else if nonprofit {
        "收支净额"
    } else {
        "净利润"
    };
    let year = y * 100;
    let mut points = BTreeSet::from([year, from - 1, to]);
    if let Some(extra) = a["points"].as_array() {
        for p in extra {
            let p = p.as_i64().context("时点错误")?;
            ensure!(p >= year && p <= to, "取样点不在本年度");
            points.insert(p);
        }
    }
    let mut totals: BTreeMap<i64, Totals> = BTreeMap::new();
    let mut income = Totals::new();
    let mut changes = Totals::new();
    let mut trace = vec![];
    let mut opening_trace = vec![];
    let mut warnings = BTreeSet::new();
    let unknown:i64=c.query_row("SELECT count(distinct code) FROM entries WHERE k='B' AND parent_state='未知' AND p BETWEEN ? AND ?",[from,to],|r|r.get(0))?;
    if unknown>0 { warnings.insert(format!("{unknown} 个科目缺少上级依据。仅列现有明细口径，不能认定一级科目完整。")); }
    let gaps:i64=c.query_row("SELECT count(distinct code) FROM entries WHERE k='H' AND coverage IN ('部分','未知') AND p BETWEEN ? AND ?",[from,to],|r|r.get(0))?;
    if gaps>0 { warnings.insert(format!("{gaps} 个科目的辅助明细未核平，请核对原表及未分配差额。")); }
    let mut balance_warnings = BTreeSet::new();
    let mut income_warnings = BTreeSet::new();
    let coverage = crate::analysis::report_period(c, a)?;
    if !coverage.ok {
        income_warnings.insert(format!(
            "{}，缺少分月依据，累计数不能代替单月",
            coverage.label
        ));
    }
    let mut detail = vec![];
    let mut accounts = Catalog::new();
    let mut names = BTreeMap::new();
    let mut pending = vec![];
    let mut overrides = vec![];
    let end = if to % 100 == 12 { to + 87 } else { to };
    let tags=sets(c,&format!("SELECT code,sum(amt),sum(CASE WHEN why LIKE '%待核%' THEN ifnull(dr,0)-ifnull(cr,0) ELSE 0 END) FROM closing z CROSS JOIN entries e ON e.id=z.id WHERE p BETWEEN {from} AND {end} GROUP BY code"))?;
    let renamed = balance::AccountNames::changed_paths(c, from, end)?;
    let mut excluded = BTreeMap::new();
    for r in tags {
        excluded.insert(r[0].clone(), (r[1].parse::<i64>()?, r[2].parse::<i64>()?));
    }
    if c.query_row("SELECT EXISTS(SELECT 1 FROM closing z CROSS JOIN entries e ON e.id=z.id WHERE p BETWEEN ? AND ? AND why LIKE '%待核%')",[from,end],|r|r.get::<_,bool>(0))?{income_warnings.insert("部分结转待核，请到对方科目分析查看原行".into());}
    let mut direct = Totals::new();
    if nonprofit {
        for row in sets(c,&format!("SELECT name,z.why,sum(ifnull(cr,0)-ifnull(dr,0)+ifnull(z.amt,0)) FROM entries e LEFT JOIN closing z ON e.id=z.id WHERE k='J' AND p BETWEEN {from} AND {end} AND (name LIKE '%利润分配%' OR name LIKE '%未分配利润%' OR name LIKE '%本年利润%' OR name LIKE '%本年收益%' OR name LIKE '%收益分配%' OR name LIKE '%未分配收益%' OR name LIKE '%限定性净资产%' OR name LIKE '%以前年度净资产调整%') GROUP BY name,z.why"))?{
 let n=row[2].parse::<i64>()?;
 let key=if restricted(&row[0]){"限定性净资产"}else{"非限定性净资产"};
 put(&mut direct,key,n)?;
 let item=if row[1]=="净资产转换"{"内部转换"}else if v.contains("2026"){"以前年度净资产调整"}else{"其他直接变动"};
 put(&mut income,&format!("{key}·{item}"),n)?;
 }
    }
    if let Some(edits) = a["edits"].as_array().filter(|_| a["readOnly"] != true) {
        if !edits.is_empty() {
            cfg.enabled = true;
        }
        for edit in edits {
            overrides.push(reclass::save(c, y, v, edit)?)
        }
    }
    let mut missing = false;
    let mut invalid = BTreeMap::<i64, BTreeSet<String>>::new();
    let mut invalid_income = BTreeSet::<String>::new();
    let mut reliability = json!({});
    let mut parts = vec![];
    let mut inactive = BTreeSet::new();
    let mut active = BTreeSet::new();
    let mut pending_close = BTreeSet::new();
    for row in sets(c,&format!("SELECT DISTINCT code FROM closing z JOIN entries e USING(id) WHERE p BETWEEN {from} AND {end} AND z.why LIKE '%待核%'
      AND (z.why!='权益变动待核' OR EXISTS(SELECT 1 FROM entries j JOIN closing x USING(id) WHERE j.v=e.v AND x.why='损益待核'))
      AND NOT EXISTS (SELECT 1 FROM entries j JOIN closing x USING(id) WHERE j.v=e.v GROUP BY j.v
        HAVING sum(x.manual)>0 AND sum(CASE WHEN x.why='权益变动待核' THEN ifnull(j.dr,0)-ifnull(j.cr,0) ELSE x.amt END)=0)"))?{pending_close.insert(row[0].clone());}
    let mut pending_vouchers = BTreeMap::<String, Vec<String>>::new();
    if !pending_close.is_empty() {
        for row in sets(
            c,
            &format!(
                "SELECT DISTINCT code,v FROM closing JOIN entries USING(id)
            WHERE p BETWEEN {from} AND {end} AND why LIKE '%待核%' ORDER BY code,v"
            ),
        )? {
            pending_vouchers
                .entry(row[0].clone())
                .or_default()
                .push(row[1].clone());
        }
    }
    let mut bad_direct = false;

    // 发生额统一从余额查询取。序时账另按借、贷两边核验覆盖，不能用个别月份替换整个区间。
    let mut uncertain = false;
    let mut journal = BTreeMap::new();
    // 余额表与序时账可分月互补，只有覆盖相同才比较区间总数。
    let same_scope = c.query_row(
        "SELECT count(DISTINCT p) FROM flows WHERE p BETWEEN ? AND ?",
        [from, to],
        |r| r.get::<_, i64>(0),
    )? == to - from + 1;
    let sql = format!(
        "SELECT code,sum(ifnull(dr,0)),sum(ifnull(cr,0)) FROM flows
        WHERE p BETWEEN {from} AND {end} GROUP BY code"
    );
    for row in sets(c, &sql)? {
        journal.insert(
            row[0].clone(),
            (row[1].parse::<i64>()?, row[2].parse::<i64>()?),
        );
    }
    let mut idle = BTreeMap::new();
    if coverage.ok {
        let verified = verified_idle(c, from, to)?;
        if !verified.is_empty() {
            let hierarchy = balance::AccountNames::load(c, y)?;
            for row in verified {
                let code = &row[0];
                let name = hierarchy
                    .full(c, code, &row[1])?
                    .unwrap_or_else(|| row[1].clone());
                if cfg.map_names.get(code).is_some_and(|n| n != &name) {
                    continue;
                }
                let (Some(rule), false) = resolve(&cat, &cfg, v, code, &name) else {
                    continue;
                };
                if !rule.profit() {
                    continue;
                }
                idle.insert(code.clone(), (row[2].clone(), row[3].clone()));
                income.entry(rule.item.clone()).or_default();
                income.entry(format!("科目:{code}")).or_default();
                if rule.item == "财务费用" {
                    for k in ["利息收入", "利息费用"] {
                        if cfg.disclosures.get(code).map_or_else(
                            || name.contains(k) || k == "利息费用" && name.contains("利息支出"),
                            |s| s == k,
                        ) {
                            income.entry(format!("其中：{k}")).or_default();
                        }
                    }
                }
                accounts.insert(code.clone(), rule);
                names.insert(code.clone(), name);
            }
        }
    }
    let mut mapped = BTreeMap::<String, BTreeMap<i64, String>>::new();
    let mut nonzero_open = BTreeSet::new();
    for &point in &points {
        let open = point == year || point == from - 1;
        let q = Query {
            // 经营趋势与原账月度账使用同一批分录，再按映射扣除已确认结转。
            page: if point==to && from==to && a["monthlyJournal"]==true { "月间".into() } else { String::new() },
            from: if point == to || point == from - 1 {
                from
            } else {
                year + 1
            },
            to: if point == year {
                to
            } else if open {
                from
            } else {
                point
            },
            full: true,
            level: usize::MAX,
            ..Default::default()
        };
        let table = if open {
            balance::opening(c, &q)?
        } else {
            balance::build(c, &q, false)?
        };
        let rows = table.rows;
        if rows.iter().any(|r| r[13].contains(balance::SOURCE)) {
            warnings.insert(balance::NOTICE.to_owned());
        }
        let directory=balance::period_paths(c,q.from,q.to)?;
        if point == to {
            check_children(&directory,&rows, &mut balance_warnings)?;
        }
        let mut t = Totals::new();
        let mut raw = Totals::new();
        let mut local = Catalog::new();
        let mut unavailable = BTreeSet::new();

        let parents=rows.iter().flat_map(|r|balance::path_for(&directory,&r[0])).collect::<BTreeSet<_>>();
        for r in &rows {
            let code = &r[0];
            let mut name = &r[1];
            let synthetic;
            if code.ends_with("推算滚存") && name.ends_with("未分配利润（推算滚存）")
            {
                synthetic = format!(
                    "{}（推算滚存）",
                    if nonprofit {
                        "非限定性净资产"
                    } else {
                        retained
                    }
                );
                name = &synthetic;
            }
            if parents.contains(code.as_str()) {
                continue;
            }
            names.insert(code.clone(), name.clone());
            let renamed_rule = cfg.map_names.get(code).filter(|old| *old != name);
            if let Some(old) = renamed_rule.filter(|_| point == to) {
                warnings.insert(format!("{code} 原归属适用于“{old}”，本次名称为“{name}”"));
                pending.push(json!({"code":code,"name":name,"oldName":old,"reason":"名称变动","opening":r[5],"closing":r[9],"dr":r[6],"cr":r[7]}));
            }
            let (mut rule, inferred) = resolve(&cat, &cfg, v, code, name);
            let name_conflict = name.split('/').any(|part| part == balance::NAME_CONFLICT);
            let open_bal = signed(r, 4)?;
            let balance = if open { open_bal } else { signed(r, 8)? };
            if (!cfg.maps.contains_key(code) || renamed_rule.is_some())
                && !name_conflict
                && v.starts_with("一般企业")
            {
                match root(name) {
                    "内部往来" if balance.is_some() => {
                        let target = if balance.unwrap() < 0 {
                            "其他应付款"
                        } else {
                            "其他应收款"
                        };
                        rule = cat.get(target).cloned();
                        if balance != Some(0) {
                            warnings.insert(format!(
                                "{code} {name} 按余额方向建议{target}，请按往来对象复核"
                            ));
                        }
                    }
                    "研发支出" if code == "5301" || balance::is_child_code("5301", code) => {
                        // 转入费用的分录由收方损益科目取数，留在研发科目的余额单列复核。
                        let direct_close = c.query_row("SELECT EXISTS(SELECT 1 FROM entries j JOIN entries e
                            ON e.v=j.v AND e.k='J' WHERE j.k='J' AND j.code=?1 AND j.p BETWEEN ?2 AND ?3
                            AND ifnull(j.cr,0)<>0 AND (e.code='4103' OR e.name='本年利润'))",
                            rusqlite::params![code,from,end],|r|r.get::<_,bool>(0))?;
                        if !direct_close {
                            rule = cat.get("开发支出").cloned();
                            if point == to && balance != Some(0) {
                                warnings.insert("研发支出账面留存余额建议列开发支出，请复核资本化条件及费用化转出".into());
                            }
                        } else {
                            rule = None;
                            warnings.insert(format!(
                                "{code} 研发支出直接转入本年利润，请核实费用化金额"
                            ));
                        }
                    }
                    _ => {}
                }
            }
            if open {
                // 年中查询也要保留年初非零或缺失的证据。
                if open_bal != Some(0) {
                    nonzero_open.insert(code.clone());
                } else if rule.is_none() && !name_conflict {
                    continue;
                }
                if name_conflict {
                    pending.push(json!({"point":point,"code":code,"name":name,"opening":open_bal.map(money)}));
                }
            }
            if inferred {
                warnings.insert(format!("{code} {name} 按编码推断，请复核"));
            }
            let pending_row = || {
                json!({
                    "code":code, "name":name, "opening":open_bal.map(money),
                    "closing":balance.map(money), "dr":r[6], "cr":r[7]
                })
            };
            let cancelled = rule.as_ref().is_some_and(|x| x.kind == "取消");
            let Some(rule) = rule.filter(|_| !cancelled) else {
                if point == to {
                    // 期初的旧映射不能代替期末未能确认的映射。
                    accounts.remove(code);
                    idle.remove(code);
                    let balance_only = balance_class(&cat, code, name, v).is_some()
                        || open_bal == Some(0)
                            && balance == Some(0)
                            && is_balance_only(&cat, code, name, v);
                    let movement = val(&r[6])? != 0 || val(&r[7])? != 0;
                    if !cancelled
                        && !name_conflict
                        && !nonzero_open.contains(code)
                        && open_bal == Some(0)
                        && balance == Some(0)
                        && (balance_only || !movement)
                    {
                        continue;
                    }
                    pending.push(pending_row());
                    if !balance_only && movement {
                        invalid_income.insert(profit.into());
                        uncertain = true;
                    }
                }
                let reason = if cancelled {
                    "已取消映射"
                } else {
                    "未映射"
                };
                if balance != Some(0) {
                    balance_warnings.insert(format!("{code} {name} {reason}"));
                }
                if point == to
                    && balance_class(&cat, code, name, v).is_none()
                    && (val(&r[6])? != 0 || val(&r[7])? != 0)
                {
                    income_warnings.insert(format!(
                        "{code} {name} {reason}，借方 {}，贷方 {}",
                        r[6], r[7]
                    ));
                }
                if balance != Some(0) {
                    let class = balance_class(&cat, code, name, v);
                    match (class, balance) {
                        (Some(k), Some(n)) if !cancelled && !name_conflict => {
                            let amount = if k == "资产" {
                                n
                            } else {
                                n.checked_neg().context("待分配金额超限")?
                            };
                            put(&mut t, &format!("待分配{k}"), amount)?;
                            balance_warnings.insert(format!(
                                "{point} {code} {name} 待分配{k} {} 元",
                                money(amount)
                            ));
                        }
                        (Some(k), _) => {
                            unavailable.insert(format!("{k}合计"));
                        }
                        _ => {
                            unavailable
                                .extend(["资产合计", "负债合计", "权益合计"].map(str::to_owned));
                        }
                    }
                }
                if point == to || point == from - 1 {
                    let axis = if point == to { "closing" } else { "opening" };
                    let known = balance.is_some()
                        && !cancelled
                        && !name_conflict
                        && balance_class(&cat, code, name, v).is_some();
                    reliability[code][axis] =
                        json!(if known { "有效数值" } else { "缺依据" });
                    reliability[code][format!("{axis}Reason")] = json!(reason);
                    if point == to {
                        for k in ["movement", "closingTransfer", "reclass"] {
                            if known && k == "movement" && !r[6].is_empty() && !r[7].is_empty() {
                                reliability[code][k] = json!("有效数值");
                                continue;
                            }
                            if known && k == "closingTransfer" {
                                reliability[code][k] = json!("不适用");
                                continue;
                            }
                            reliability[code][k] = json!("缺依据");
                            reliability[code][format!("{k}Reason")] = json!(reason);
                        }
                    }
                }
                continue;
            };
            if point == to && inferred {
                pending.push(pending_row());
            }
            let item = rule.item.as_str();
            ensure!(
                cat.get(item).is_some_and(|x| x.kind == rule.kind)
                    && matches!(rule.side, -1 | 1)
                    && matches!(rule.show, -1 | 1)
                    && (-1..=1).contains(&rule.add),
                "科目 {code} 映射的制度、项目或方向无效"
            );
            local.insert(code.clone(), rule.clone());
            accounts.insert(code.clone(), rule.clone());
            // 仅在同一编码实际取到余额的时点间补零，不覆盖缺依据或其他科目的金额。
            if !rule.profit() && balance.is_some() {
                let history = mapped.entry(code.clone()).or_default();
                for (&p, old) in history.iter().filter(|(_, old)| old.as_str() != item) {
                    if !invalid[&p].contains(item) {
                        totals
                            .get_mut(&p)
                            .unwrap()
                            .entry(item.to_owned())
                            .or_default();
                    }
                    t.entry(old.clone()).or_default();
                }
                history.insert(point, item.to_owned());
            }
            if point == from - 1 || point == to {
                let axis = if point == to { "closing" } else { "opening" };
                reliability[code][axis] = if balance.is_some() {
                    json!("有效数值")
                } else {
                    json!("缺依据")
                };
                if balance.is_none() {
                    reliability[code][format!("{axis}Reason")] = json!(r[13]);
                }
            }
            if balance.is_none() {
                balance_warnings.insert(format!("{point} {code} 余额待核 · {}", r[13]));
                missing = true;
                if rule.profit() {
                    unavailable.insert("其中：未结转本期损益".to_owned());
                    unavailable.insert(
                        if nonprofit {
                            if restricted(name) {
                                "限定性净资产"
                            } else {
                                "非限定性净资产"
                            }
                        } else {
                            retained
                        }
                        .to_owned(),
                    );
                } else {
                    unavailable.insert(item.to_owned());
                }
            }
            let n = balance.unwrap_or_default();
            if point == from - 1 && a["readOnly"] == true {
                let key = if rule.profit() {
                    if nonprofit {
                        if restricted(name) {
                            "限定性净资产"
                        } else {
                            "非限定性净资产"
                        }
                    } else {
                        retained
                    }
                } else {
                    item
                };
                let displayed = balance
                    .map(|n| {
                        money(if rule.profit() {
                            -n
                        } else {
                            n * rule.side * rule.show
                        })
                    })
                    .unwrap_or_default();
                let why = if point != year {
                    format!("{from} 期初")
                } else if r[13].contains(balance::SOURCE) {
                    format!("{y} 年初余额 · {}", r[13])
                } else {
                    format!("{y} 年初余额")
                };
                opening_trace.push(json!({"item":key,"code":code,"name":name,"amount":displayed,"from":from,"to":from,"why":why,"src":r[14],"line":r[15]}))
            }
            // 备抵参与资产净额计算，不是可以转出的客户或供应商原值。
            if balance.is_some() && !allowance(name) {
                raw.insert(code.clone(), n);
            }
            let paths = renamed.get(code).filter(|paths| {
                point == to
                    && (rule.profit()
                        || paths.values().any(|path| {
                            resolve(&cat, &cfg, v, code, path)
                                .0
                                .is_some_and(|r| r.profit())
                        }))
            });
            let months = if let Some(paths) = paths {
                split_profit(c, &q, r, paths, &cat, &cfg, v)?
            } else {
                None
            };
            let ambiguous = paths.is_some() && months.is_none();
            if ambiguous {
                if !rule.profit() {
                    uncertain = true;
                    for k in [profit, "利润总额", "营业利润"] {
                        invalid_income.insert(k.into());
                    }
                    invalid_income.insert(format!("科目:{code}"));
                    unavailable.insert(item.to_owned());
                }
                income_warnings
                    .insert(format!("{code} 同码异名，分月用途或发生额缺依据，损益待核"));
                pending.push(
                    json!({"code":code,"name":name,"dr":r[6],"cr":r[7],"reason":"分月用途待核"}),
                );
                for old in renamed[code].values() {
                    if let Some(old) = resolve(&cat, &cfg, v, code, old).0.filter(Rule::profit) {
                        invalid_income.insert(old.item);
                    }
                }
            }
            let (removed, pending) = excluded.get(code).copied().unwrap_or_default();
            let (dr, cr) = (val(&r[6])?, val(&r[7])?);
            if point == to {
                if !journal.contains_key(code)
                    && dr == 0
                    && cr == 0
                    && signed(r, 4)? == Some(0)
                    && balance == Some(0)
                {
                    inactive.insert(item.to_owned());
                } else {
                    active.insert(item.to_owned());
                }
            }
            let net = dr.checked_sub(cr).context("发生额超限")?;
            // 原凭证可能只记“提取法定盈余公积”等明细名，按完整归属计入直接变动。
            if point == to && !nonprofit && rule.item == retained {
                let (debit, credit) = journal.get(code).copied().unwrap_or_default();
                let change = i128::from(credit) - i128::from(debit) + i128::from(removed);
                put(&mut direct, retained, change.try_into()?)?;
            }
            let (jd, jc) = journal.get(code).copied().unwrap_or_default();
            let mismatch = r[13].contains("账表发生额不符")
                || same_scope && !r[6].is_empty() && (dr, cr) != (jd, jc);
            if point == to && mismatch {
                warnings.insert(format!(
                    "{code} 账表发生额或覆盖区间不一致，请核对分月来源及调整期"
                ));
            }
            let incomplete_flow = table
                .incomplete_flows
                .contains(&(code.clone(), String::new()));
            // 缺月仍列已知发生额，独立标记资料不完整。调整期口径不明时金额本身不可用。
            let flow_missing =
                ambiguous || r[6].is_empty() && (incomplete_flow || !idle.contains_key(code));
            let closing_missing = pending_close.contains(code)
                || rule.profit()
                    && (mismatch || !same_scope && dr != 0 && cr != 0 && (dr, cr) != (jd, jc));
            if point == to {
                reliability[code]["movement"] = json!(if flow_missing || incomplete_flow {
                    "缺依据"
                } else {
                    "有效数值"
                });
                reliability[code]["closingTransfer"] = json!(if closing_missing {
                    "缺依据"
                } else {
                    "有效数值"
                });
                reliability[code]["reclass"] = json!(if cfg.enabled {
                    "有效数值"
                } else {
                    "不适用"
                });
                if flow_missing || incomplete_flow {
                    reliability[code]["movementReason"] =
                        json!(if r[13].contains("发生额资料不全") {
                            "发生额资料不全"
                        } else if incomplete_flow {
                            "调整期借贷发生额缺依据"
                        } else if ambiguous {
                            "同码异名，分月用途待核"
                        } else {
                            "缺少区间发生额"
                        });
                }
                if closing_missing {
                    reliability[code]["closingTransferReason"] = json!("结转凭证或金额待核");
                }
                if pending_close.contains(code) && !rule.profit() {
                    bad_direct = true;
                }
            }
            let profit_key = |label: &str| {
                if !nonprofit {
                    retained
                } else if restricted(label) {
                    "限定性净资产"
                } else {
                    "非限定性净资产"
                }
            };
            if rule.profit() {
                put(&mut t, profit_key(name), -n)?;
                put(&mut t, "其中：未结转本期损益", -n)?;
            }
            for part in 0..months.as_ref().map_or(1, Vec::len) {
                let (r, rule, name, net, removed, pending, period) = if let Some(rows) = &months {
                    let x = &rows[part];
                    (
                        &x.row,
                        &x.rule,
                        &x.row[1],
                        x.net,
                        x.removed,
                        x.pending,
                        Some(x.period),
                    )
                } else {
                    (r, &rule, name, net, removed, pending, None)
                };
                let item = rule.item.as_str();
                let movement = i128::from(net) - i128::from(removed);
                let shown = i64::try_from(movement * i128::from(rule.side) * i128::from(rule.show))
                    .context("报表发生额超限")?;
                let contribution = shown.checked_mul(rule.add).context("损益金额超限")?;
                let source = if rule.profit() {
                    let key = profit_key(name);
                    if point == to {
                        let category = if name.contains("终止经营") {
                            "终止经营"
                        } else if item == "所得税费用" {
                            "所得税费用类"
                        } else if matches!(item, "投资收益" | "公允价值变动收益")
                            || name.contains("利息收入")
                        {
                            "投资类别"
                        } else if item == "财务费用" {
                            "筹资类别"
                        } else {
                            "经营类别"
                        };
                        if v == "一般企业·2026列报" {
                            parts.push(json!({"code":code,"item":item,"category":category,"sign":rule.add,"amount":if flow_missing||closing_missing{None}else{Some(money(shown))}}));
                        }
                        if flow_missing || closing_missing {
                            uncertain = true;
                            income_warnings.insert(format!("{code} 损益发生额与凭证不符或区间发生额缺失，结转待核，相关利润表项目暂不出数"));
                            for k in [item, profit] {
                                invalid_income.insert(k.into());
                            }
                            invalid_income.insert(format!("科目:{code}"));
                            if item != "所得税费用" {
                                invalid_income.insert("利润总额".into());
                                if !matches!(item, "营业外收入" | "营业外支出") {
                                    invalid_income.insert("营业利润".into());
                                }
                            }
                            if v == "一般企业·2026列报" {
                                invalid_income.insert(category.into());
                            }
                            if nonprofit {
                                invalid_income.insert(format!("{}合计", rule.kind));
                                invalid_income.insert(format!("{key}·收支净额"));
                            }
                            if item == "财务费用" {
                                invalid_income
                                    .extend(["其中：利息收入".into(), "其中：利息费用".into()]);
                            }
                        } else {
                            put(&mut income, item, shown)?;
                            put(&mut income, profit, contribution)?;
                            if v == "一般企业·2026列报" {
                                put(&mut income, category, contribution)?;
                                if matches!(item, "财务费用" | "投资收益" | "公允价值变动收益")
                                {
                                    warnings.insert(format!(
                                        "{code} 请按主营业务及实际用途复核{category}归属"
                                    ));
                                }
                            }
                            if !matches!(item, "营业外收入" | "营业外支出" | "所得税费用")
                            {
                                put(&mut income, "营业利润", contribution)?
                            }
                            if !matches!(item, "所得税费用") {
                                put(&mut income, "利润总额", contribution)?
                            }
                            if item == "财务费用" {
                                for sub in ["利息收入", "利息费用"] {
                                    if cfg.disclosures.get(code).map_or_else(
                                        || {
                                            name.contains(sub)
                                                || sub == "利息费用" && name.contains("利息支出")
                                        },
                                        |s| s == sub,
                                    ) {
                                        if v == "一般企业·2026列报" {
                                            let part = parts.last_mut().unwrap();
                                            part["disclosure"] = json!(format!("其中：{sub}"));
                                            part["disclosureSign"] = json!(
                                                rule.side
                                                    * rule.show
                                                    * if sub == "利息收入" { -1 } else { 1 }
                                            );
                                        }
                                        put(
                                            &mut income,
                                            &format!("其中：{sub}"),
                                            i64::try_from(if sub == "利息收入" {
                                                -movement
                                            } else {
                                                movement
                                            })
                                            .context("利息金额超限")?,
                                        )?
                                    }
                                }
                            }
                            put(&mut changes, key, contribution)?;
                            put(&mut income, &format!("科目:{code}"), shown)?;
                            if nonprofit {
                                put(&mut income, &format!("{key}·收支净额"), contribution)?
                            }
                        }
                    }
                    shown
                } else {
                    let value = n * rule.side * rule.show;
                    put(&mut t, item, value)?;
                    if point == to {
                        income.insert(format!("科目:{code}"), value);
                    }
                    value
                };
                if point == to {
                    let mut entry = json!([
                        item,
                        code,
                        name,
                        if balance.is_none() && !rule.profit()
                            || rule.profit() && (flow_missing || closing_missing)
                        {
                            String::new()
                        } else {
                            money(source)
                        },
                        money(net),
                        money(removed),
                        money(pending),
                        if period.is_some() {
                            signed(r, 8)?
                        } else {
                            balance
                        }
                        .map(money)
                        .unwrap_or_default(),
                        r[13],
                        r[14],
                        r[15]
                    ]);
                    if let Some(p) = period {
                        entry.as_array_mut().unwrap().extend([
                            json!(p.to_string()),
                            json!((rule.side * rule.show).to_string()),
                        ]);
                    }
                    trace.push(entry);
                }
            }
        }
        category_totals(&mut t, &cat)?;
        if cfg.enabled {
            let before = t["平衡差额"];
            detail.extend(reclass::apply(
                c,
                point,
                &q,
                &cfg,
                &cat,
                &local,
                &raw,
                &mut t,
                v,
                &mut balance_warnings,
                &mut unavailable,
            )?);
            category_totals(&mut t, &cat)?;
            ensure!(t["平衡差额"] == before, "重分类导致平衡差额变化");
        }
        if matches!(
            VERSIONS[v][2].as_str(),
            Some("企业" | "小企业" | "民非" | "农集")
        ) {
            for k in ["资产", "负债"] {
                for (prefix, is_current) in [("流动", true), ("非流动", false)] {
                    let n = t
                        .iter()
                        .filter(|(s, _)| {
                            current(s) == is_current && cat.get(*s).is_some_and(|r| r.kind == k)
                        })
                        .map(|(_, n)| i128::from(*n))
                        .sum::<i128>();
                    t.insert(
                        format!("{prefix}{k}合计"),
                        n.try_into().context("合计金额超限")?,
                    );
                }
            }
        }
        if point == to && cfg.enabled {
            for (code, rule) in &local {
                if unavailable.contains(&rule.item) && !rule.profit() {
                    reliability[code]["reclass"] = json!("缺依据");
                    reliability[code]["reclassReason"] = json!("往来分户、目标或税额待核");
                }
            }
        }
        for class in ["资产", "负债", "权益"] {
            let total = format!("{class}合计");
            let unknown = rows.is_empty() || unavailable.contains(&total);
            let mut bad = unknown;
            for (prefix, is_current) in [("流动", true), ("非流动", false)] {
                if unknown
                    || unavailable.iter().any(|k| {
                        cat.get(k).is_some_and(|r| r.kind == class) && current(k) == is_current
                    })
                {
                    bad = true;
                    let key = format!("{prefix}{total}");
                    if t.contains_key(&key) {
                        unavailable.insert(key);
                    }
                }
            }
            if bad
                || class == "权益"
                    && (unavailable.contains(retained)
                        || unavailable.contains("其中：未结转本期损益"))
            {
                unavailable.insert(total.clone());
                unavailable.insert("平衡差额".into());
            }
            if unavailable.contains(&total) || t.contains_key(&format!("待分配{class}")) {
                let mut assigned = t
                    .iter()
                    .filter(|(item, _)| {
                        !unavailable.contains(*item)
                            && cat.get(*item).is_some_and(|rule| rule.kind == class)
                    })
                    .map(|(_, n)| i128::from(*n))
                    .peekable();
                if assigned.peek().is_some() {
                    let n = i64::try_from(assigned.sum::<i128>()).context("已归属金额超限")?;
                    t.insert(format!("已归属{class}小计"), n);
                }
            }
        }
        for key in &unavailable {
            t.remove(key);
        }
        invalid.insert(point, unavailable);
        if let Some(&n) = t.get("平衡差额").filter(|&&n| n != 0) {
            balance_warnings.insert(format!("{point} 资产负债表不平，差额 {} 元", money(n)));
        }
        totals.insert(point, t);
    }
    for row in &trace {
        if let Some(code) = row[1].as_str() {
            idle.remove(code);
        }
    }
    for (code, (src, line)) in &idle {
        trace.push(json!([
            accounts[code].item,
            code,
            names[code],
            "0.00",
            "0.00",
            "0.00",
            "0.00",
            "",
            "已导入分录与原表累计借贷核平，本期无分录",
            src,
            line
        ]));
    }
    for key in overrides {
        ensure!(
            detail
                .iter()
                .any(|r| r["id"] == key || r["legacyId"] == key),
            "重分类来源已变或已停用，刷新后重试"
        )
    }
    let initial = &totals[&(from - 1)];
    let closing = &totals[&to];
    let mut checks = vec![];
    for key in if nonprofit {
        vec!["限定性净资产", "非限定性净资产"]
    } else {
        vec![retained]
    } {
        let begin = get(initial, key);
        let net = get(&changes, key);
        let delta = get(&direct, key);
        let calc = i64::try_from(i128::from(begin) + i128::from(net) + i128::from(delta))
            .context("勾稽金额超限")?;
        let actual = get(closing, key);
        let known =
            initial.contains_key(key) && closing.contains_key(key) && !uncertain && !bad_direct;
        if known && actual != calc {
            balance_warnings.insert(format!(
                "{key} 勾稽差额 {} 元，请核对损益结转及直接变动",
                money(actual.checked_sub(calc).context("勾稽差额超限")?)
            ));
        }
        checks.push(json!([
            key,
            initial.get(key).copied().map(money).unwrap_or_default(),
            if uncertain { String::new() } else { money(net) },
            if bad_direct {
                String::new()
            } else {
                money(delta)
            },
            if !uncertain && !bad_direct && initial.contains_key(key) {
                money(calc)
            } else {
                String::new()
            },
            closing.get(key).copied().map(money).unwrap_or_default(),
            if known {
                money(actual.checked_sub(calc).context("勾稽差额超限")?)
            } else {
                "待核".into()
            }
        ]));
        if farm && initial.contains_key(key) {
            income.insert("年末未分配收益".into(), calc);
        }
        if nonprofit {
            income.insert(
                format!("{key}·本期变动"),
                net.checked_add(delta).context("本期变动超限")?,
            );
            if initial.contains_key(key) {
                income.insert(format!("{key}·期末"), calc);
            }
        }
    }
    if nonprofit || farm {
        income.remove("营业利润");
        income.remove("利润总额");
    }
    if !journal.is_empty() {
        income.entry(profit.into()).or_default();
    }
    if v == "一般企业·2026列报" {
        income.remove("营业利润");
        income.remove("利润总额");
        let op = get(&income, "经营类别");
        let both = op
            .checked_add(get(&income, "投资类别"))
            .context("经营及投资利润超限")?;
        let cont = i64::try_from(
            i128::from(both)
                + i128::from(get(&income, "筹资类别"))
                + i128::from(get(&income, "所得税费用类")),
        )
        .context("持续经营利润超限")?;
        for (k, n) in [
            ("经营利润", op),
            ("经营及投资利润", both),
            ("持续经营利润", cont),
        ] {
            income.insert(k.into(), n);
        }
    }
    if matches!(VERSIONS[v][2].as_str(), Some("银行" | "证券")) {
        for (k, plus, minus) in [
            ("利息净收入", "利息收入", "利息支出"),
            ("手续费及佣金净收入", "手续费及佣金收入", "手续费及佣金支出"),
        ] {
            if income.contains_key(plus) || income.contains_key(minus) {
                income.insert(
                    k.into(),
                    get(&income, plus)
                        .checked_sub(get(&income, minus))
                        .context("净收入超限")?,
                );
            }
        }
    }
    if v == "一般企业·2026列报" {
        warnings.insert(
            "2026年发布的新列报准则分批自2027年起执行，2026年样表用于衔接测算，须核实适用年度"
                .into(),
        );
    }
    if nonprofit {
        for (kind, name) in [("收入", "收入合计"), ("费用", "费用合计")] {
            let mut values = cat
                .iter()
                .filter(|(_, rule)| rule.kind == kind)
                .filter_map(|(k, _)| income.get(k).copied())
                .peekable();
            if values.peek().is_some() {
                let total = values.map(i128::from).sum::<i128>();
                income.insert(name.into(), total.try_into()?);
            }
        }
    }
    if farm && initial.contains_key(retained) {
        income.insert("年初未分配收益".into(), get(initial, retained));
        income.insert("其他转入及分配净额".into(), get(&direct, retained));
    }
    for &(name, parts) in SUBTOTALS {
        if parts.iter().any(|(item, _)| income.contains_key(*item))
            && match name {
                "经营收益" | "收益总额" => farm,
                "净资产变动额" => nonprofit,
                "已赚保费" => v == "保险·旧准则",
                "保险服务业绩" => v == "保险·新准则",
                _ => true,
            }
        {
            let total = parts
                .iter()
                .map(|(k, sign)| get(&income, k) as i128 * *sign as i128)
                .sum::<i128>();
            income.insert(name.into(), total.try_into()?);
        }
    }
    for (total, keys) in [
        ("利息净收入", &["利息收入", "利息支出"][..]),
        (
            "手续费及佣金净收入",
            &["手续费及佣金收入", "手续费及佣金支出"],
        ),
        ("经营利润", &["经营类别"]),
        ("经营及投资利润", &["经营利润", "投资类别"]),
        (
            "持续经营利润",
            &["经营及投资利润", "筹资类别", "所得税费用类"],
        ),
    ] {
        if keys.iter().any(|k| invalid_income.contains(*k)) {
            invalid_income.insert(total.into());
        }
    }
    for &(total, keys) in SUBTOTALS {
        if keys.iter().any(|(k, _)| invalid_income.contains(*k)) {
            invalid_income.insert(total.into());
        }
    }
    if farm && (bad_direct || uncertain || !initial.contains_key(retained)) {
        invalid_income.insert("年末未分配收益".into());
    }
    if nonprofit && (bad_direct || uncertain) {
        invalid_income.insert("净资产变动额".into());
        for key in ["限定性净资产", "非限定性净资产"] {
            invalid_income.insert(format!("{key}·本期变动"));
            invalid_income.insert(format!("{key}·期末"));
        }
    }
    if invalid_income.contains(profit) {
        if let Some(&amount) = income.get(profit) {
            income.insert("已归属损益小计".into(), amount);
        }
    }
    for k in &invalid_income {
        income.remove(k);
    }
    for (code, rule) in &accounts {
        if !rule.profit() && invalid[&to].contains(&rule.item) {
            income.remove(&format!("科目:{code}"));
        }
    }
    let mut env = income.clone();
    env.extend(closing.clone());
    for k in cfg.forms.keys() {
        ensure!(
            k != "负债和权益合计"
                && !cat.contains_key(k)
                && !env.contains_key(k)
                && !invalid_income.contains(k)
                && !invalid[&to].contains(k)
                && !k.trim().is_empty(),
            "自定义项目不得覆盖内置项目"
        )
    }
    let (custom, notices) = formula::checked(&cfg.forms, &env)?;
    income_warnings.extend(notices);
    let inputs = env
        .iter()
        .filter(|(k, _)| cfg.forms.values().any(|s| s.contains(k.as_str())))
        .map(|(k, n)| (k.clone(), money(*n)))
        .collect::<BTreeMap<_, _>>();
    income.retain(|s, _| !s.starts_with("科目:"));
    income.extend(custom);
    if !overlap_safe(&cfg, &cat) {
        anyhow::bail!("不允许转入合计、其中项、公式项或不适用项目")
    }
    if missing {
        balance_warnings.insert("资料不完整，仅列已知部分，不据此认定平衡".into());
    }
    if names.is_empty() {
        warnings.insert("区间没有可用账簿".into());
    }
    if saved != v && !saved.is_empty() {
        warnings.insert("制度版本已切换，人工映射请重新复核".into());
    }
    if a["readOnly"] != true
        && (a["save"] == true
            || a["edits"].is_array()
            || db::setting(c, &format!("表样:{v}:{y}"))?.is_empty())
    {
        cfg.map_names.retain(|code, _| cfg.maps.contains_key(code));
        for (code, name) in &names {
            if cfg.maps.contains_key(code) {
                cfg.map_names
                    .entry(code.clone())
                    .or_insert_with(|| name.clone());
            }
        }
        db::put(c, &format!("表样:{v}:{y}"), &serde_json::to_string(&cfg)?)?;
    }
    if a["readOnly"] != true && a["save"] == true {
        db::put(c, &format!("制度:{y}"), v)?
    }
    let mut bs = totals
        .values()
        .flat_map(|t| t.keys())
        .chain(invalid.values().flatten())
        .chain(cat.iter().filter(|(_, r)| !r.profit()).map(|(n, _)| n))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|k| {
            let mut row = vec![k.clone()];
            for t in totals.values() {
                row.push(t.get(k).copied().map(displayed).unwrap_or_default())
            }
            row
        })
        .collect::<Vec<_>>();
    // 保留历史映射和已取到的值，仅隐藏其他行业的空白备选行。
    let industry = VERSIONS[v][2].as_str().unwrap();
    let financial = matches!(industry, "银行" | "证券" | "保险");
    bs.retain(|row| {
        if invalid.values().any(|items| items.contains(&row[0]))
            || row[1..].iter().any(|x| !x.is_empty())
        {
            return true;
        }
        match row[0].as_str() {
            "买入返售金融资产" | "卖出回购金融资产款" | "一般风险准备" => {
                financial
            }
            "应收款项融资" => industry == "企业" && !v.contains("旧"),
            "商誉"
            | "交易性金融资产"
            | "递延所得税资产"
            | "递延所得税负债"
            | "应付债券"
            | "其他权益工具"
            | "其他综合收益" => financial || industry == "企业",
            "存货"
            | "其他流动资产"
            | "其他流动负债"
            | "一年内到期的非流动资产"
            | "一年内到期的非流动负债" => !financial,
            _ => true,
        }
    });
    // 目录决定同类项目的先后，合计紧跟对应类别。
    let order = balance_sections(v)
        .into_iter()
        .flat_map(|(_, names)| names.split_whitespace())
        .collect::<Vec<_>>();
    bs.sort_by_cached_key(|r| {
        let name = r[0].as_str();
        let group = match name {
            "流动资产合计" => 1,
            "非流动资产合计" => 3,
            "已归属资产小计" | "待分配资产" | "资产合计" => 4,
            "流动负债合计" => 6,
            "非流动负债合计" => 8,
            "已归属负债小计" | "待分配负债" | "负债合计" => 9,
            "其中：未结转本期损益" => 11,
            "权益合计" => 12,
            "平衡差额" => 13,
            _ => match cat.get(name).map(|v| v.kind.as_str()) {
                Some("资产") => {
                    if current(name) {
                        0
                    } else {
                        2
                    }
                }
                Some("负债") => {
                    if current(name) {
                        5
                    } else {
                        7
                    }
                }
                _ => 10,
            },
        };
        (group, order.iter().position(|&x| x == name))
    });
    let mut pl = income
        .keys()
        .chain(cfg.forms.keys())
        .chain(invalid_income.iter().filter(|k| !k.starts_with("科目:")))
        .chain(cat.iter().filter(|(_, r)| r.profit()).map(|(n, _)| n))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|k| {
            vec![
                k.clone(),
                income.get(k).copied().map(money).unwrap_or_default(),
            ]
        })
        .collect::<Vec<_>>();
    pl.retain(|row| {
        invalid_income.contains(&row[0])
            || !row[1].is_empty()
            || match row[0].as_str() {
                "研发费用" | "勘探费用" => industry == "企业",
                "净敞口套期损益" | "套期损益" | "公允价值变动收益" | "汇兑损益" | "其他收益" => {
                    industry != "小企业"
                }
                "营业成本" | "销售费用" | "管理费用" | "财务费用" => !financial,
                _ => true,
            }
    });
    pl.sort_by_key(|r| match r[0].as_str() {
        "营业收入" | "经营收入" | "保险服务收入" => 0,
        "营业成本" | "经营支出" | "收入合计" => 2,
        "经营收益" | "费用合计" | "已赚保费" | "保险服务业绩" => 4,
        "营业利润" | "经营利润" => 4,
        "营业外收入" | "营业外支出" | "经营及投资利润" => 5,
        "利润总额" | "持续经营利润" => 6,
        "收益总额" => 6,
        "所得税费用" => 7,
        "净利润" | "本年净收益" | "收支净额" => 8,
        "年末未分配收益" | "净资产变动额" => 9,
        _ => {
            if cat.get(&r[0]).is_some_and(|x| x.kind == "收入") {
                1
            } else {
                3
            }
        }
    });
    balance_warnings.extend(warnings.iter().cloned());
    income_warnings.extend(warnings);
    let warnings = balance_warnings.union(&income_warnings).collect::<Vec<_>>();
    let result = json!({"version":v,"versions":&*VERSIONS,"title":VERSIONS[v][3],"settings":cfg,"catalog":cat,"names":names,"accounts":accounts,"points":points,"balance":bs,"income":pl,"checks":checks,"trace":trace,"openingTrace":opening_trace,"detail":detail,"warnings":warnings,"balanceWarnings":balance_warnings,"incomeWarnings":income_warnings,"incomePending":uncertain});
    let mut result = result;
    result["inactiveItems"] = json!(inactive.difference(&active).collect::<Vec<_>>());
    result["reliability"] = reliability;
    result["missingBalance"] = json!(invalid);
    result["missingIncome"] = json!(invalid_income);
    result["presentationParts"] = json!(parts);
    result["inputs"] = json!(inputs);
    result["coverage"] = json!(coverage);
    result["pending"] = json!(pending);
    result["pendingVouchers"] = json!(pending_vouchers);
    result["baseRev"] = revision(c, y, v)?;
    result["profit"] = json!(income.get(profit).copied().map(money));
    Ok(result)
}
fn overlap_safe(cfg: &Settings, cat: &Catalog) -> bool {
    cfg.groups.iter().all(|g| {
        !g.on
            || !g.target.starts_with('@')
            || cat
                .get(&g.target[1..])
                .is_some_and(|r| matches!(r.kind.as_str(), "资产" | "负债"))
    })
}

fn revision(c: &Connection, y: i64, v: &str) -> Result<Value> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        y,
        v,
        serde_json::to_string(&config(c, y, v)?)?,
        db::setting(c, &format!("修订:{v}:{y}"))?,
        db::setting(c, &format!("制度:{y}"))?,
    )
        .hash(&mut h);
    Ok(json!(format!("{:016x}", h.finish())))
}
fn items(v: &Value) -> BTreeMap<String, Value> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            (
                r[0].as_str().unwrap().to_owned(),
                r.as_array().unwrap().last().cloned().unwrap_or_default(),
            )
        })
        .collect()
}
pub fn reports_multi_year(c: &mut Connection, a: &Value) -> Result<Value> {
    let years: Vec<i64> = serde_json::from_value(a["years"].clone())?;
    let lo = a["fromMonth"].as_i64().unwrap_or(1);
    let hi = a["toMonth"].as_i64().unwrap_or(12);
    ensure!(
        !years.is_empty()
            && years.len() <= 100
            && years.iter().all(|y| (1900..=9999).contains(y))
            && (1..=12).contains(&lo)
            && (lo..=12).contains(&hi),
        "请核对年度和月份"
    );
    let load = |db: &mut Connection, ys: &[i64]| -> Result<Vec<Value>> {
        ys.iter()
            .map(|y| {
                let mut r = run(
                    db,
                    &json!({"from":y*100+lo,"to":y*100+hi,"readOnly":true,"reclass":a["reclass"]}),
                )?;
                r["year"] = json!(y);
                Ok(r)
            })
            .collect()
    };
    let cols = match db::resources::parallel_read(c, &years, load)? {
        Some(parts) => parts.into_iter().flatten().collect(),
        None => load(c, &years)?,
    };
    let mut out = json!({});
    let mut priority = (0..years.len()).collect::<Vec<_>>();
    priority.sort_by_key(|&i| std::cmp::Reverse(years[i]));
    for k in ["balance", "income"] {
        let mut rows: Vec<Vec<Value>> = Vec::new();
        // 从最新年开始。倒序遍历旧表，把独有项目插到下一共同项目之前，金额列仍按请求顺序。
        for &i in &priority {
            let source = cols[i][k].as_array().context("缺少报表项目")?;
            let mut names = rows
                .iter()
                .map(|r| r[0].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            merge_order(
                &mut names,
                &source
                    .iter()
                    .map(|r| r[0].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>(),
            );
            for (j, name) in names.iter().enumerate() {
                if rows.get(j).is_none_or(|r| r[0] != *name) {
                    let mut cells = vec![Value::Null; cols.len() + 1];
                    cells[0] = json!(name);
                    rows.insert(j, cells);
                }
            }
            for row in source {
                let index = rows.iter().position(|r| r[0] == row[0]).unwrap();
                rows[index][i + 1] = row
                    .as_array()
                    .and_then(|r| r.last())
                    .context("缺少报表金额列")?
                    .clone();
            }
        }
        out[k] = Value::Array(rows.into_iter().map(Value::Array).collect());
    }
    out["columns"] = Value::Array(cols);
    Ok(out)
}
fn mapping(c: &mut Connection, a: &Value, save: bool) -> Result<Value> {
    let y = a["year"].as_i64().context("请选择年度")?;
    let v = a["version"].as_str().context("请选择制度")?;
    ensure!((1900..=9999).contains(&y), "年度无效");
    validate(v, y)?;
    let tx = c.transaction_with_behavior(if save {
        rusqlite::TransactionBehavior::Immediate
    } else {
        rusqlite::TransactionBehavior::Deferred
    })?;
    let rev = revision(&tx, y, v)?;
    ensure!(!save || rev == a["baseRev"], "映射已变化，请重新预览");
    let from = a["from"].as_i64().unwrap_or(y * 100 + 1);
    let to = a["to"].as_i64().unwrap_or(y * 100 + 12);
    ensure!(from / 100 == y && to / 100 == y, "映射期间与年度不符");
    let mut req = json!({"from":from,"to":to,"version":v,"readOnly":true});
    let fast = save && a["fast"] == true;
    let mut cfg = config(&tx, y, v)?;
    let original = serde_json::to_string(&cfg)?;
    let cat = catalog(v);
    let mut patch = BTreeMap::new();
    if let Some(rows) = a["patch"].as_array() {
        for r in rows {
            ensure!(
                patch
                    .insert(
                        r["code"].as_str().context("缺少科目")?,
                        if r.get("side").is_some() {
                            r
                        } else {
                            r.get("item").context("缺少项目")?
                        }
                    )
                    .is_none(),
                "重复设置科目"
            );
        }
    } else if let Some(obj) = a["patch"].as_object() {
        if let Some(code) = obj.get("code").and_then(Value::as_str) {
            patch.insert(
                code,
                if obj.contains_key("side") {
                    &a["patch"]
                } else {
                    obj.get("item").context("缺少项目")?
                },
            );
        } else {
            for (k, x) in obj {
                patch.insert(k.as_str(), x);
            }
        }
    }
    ensure!(!patch.is_empty(), "请选择映射");
    let before = if fast {
        ensure!(
            from <= to && from % 100 >= 1 && to % 100 <= 12,
            "报表请选择同一年度内有效月份"
        );
        json!({"names":balance::mapping_names(&tx, to, patch.keys().copied())?})
    } else {
        run_inner(&tx, &req)?
    };
    for (code, value) in patch {
        let name = before["names"][code]
            .as_str()
            .context("当前年度无此末级科目")?;
        if value.is_null() || value == "恢复默认" {
            cfg.maps.remove(code);
            cfg.map_names.remove(code);
            continue;
        }
        let item = value
            .as_str()
            .or_else(|| value["item"].as_str())
            .context("项目名无效")?;
        let rule = if item == "取消映射" {
            Rule::new("取消映射", "取消")
        } else {
            导入映射::checked_rule(&cat, name, item)?
        };
        let rule = if value.is_object() {
            let custom: Rule = serde_json::from_value(value.clone())?;
            ensure!(
                custom.kind == rule.kind
                    && matches!(custom.side, -1 | 1)
                    && matches!(custom.show, -1 | 1)
                    && (-1..=1).contains(&custom.add),
                "人工映射规则无效"
            );
            custom
        } else {
            rule
        };
        cfg.maps.insert(code.into(), rule);
        cfg.map_names.insert(code.into(), name.into());
    }
    let after = if fast {
        Value::Null
    } else {
        req["settings"] = json!(cfg);
        run_inner(&tx, &req)?
    };
    if save {
        let key = format!("表样:{v}:{y}");
        tx.execute(
            "INSERT OR IGNORE INTO config VALUES(?,?)",
            [format!("沿用:{key}"), original],
        )?;
        db::put(&tx, &key, &serde_json::to_string(&cfg)?)?;
        db::put(&tx, &format!("修订:{v}:{y}"), rev.as_str().unwrap())?;
    }
    if fast {
        let result = json!({"year":y,"version":v,"baseRev":revision(&tx,y,v)?});
        tx.commit()?;
        return Ok(result);
    }
    let mut changes = vec![];
    for table in ["balance", "income"] {
        let old = items(&before[table]);
        let new = items(&after[table]);
        for k in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
            if old.get(k) != new.get(k) {
                changes.push(json!({"table":table,"item":k,"before":old.get(k),"after":new.get(k),"formula":cfg.forms.contains_key(k)}));
            }
        }
    }
    let delta = match (before["profit"].as_str(), after["profit"].as_str()) {
        (Some(x), Some(z)) => val(z)?.checked_sub(val(x)?).map(money),
        _ => None,
    };
    let result = json!({"year":y,"version":v,"changes":changes,"baseRev":revision(&tx,y,v)?,"profitBefore":before["profit"],"profitAfter":after["profit"],"profitDelta":delta});
    tx.commit()?;
    Ok(result)
}
pub fn preview_mapping_change(c: &mut Connection, a: &Value) -> Result<Value> {
    mapping(c, a, false)
}
pub fn patch_mapping(c: &mut Connection, a: &Value) -> Result<Value> {
    ensure!(a["readOnly"] != true, "只读状态不能保存");
    mapping(c, a, true)
}

pub(crate) fn merge_order(names: &mut Vec<String>, older: &[String]) {
    let mut at = names.len();
    for name in older.iter().rev() {
        if let Some(j) = names.iter().position(|x| x == name) {
            at = at.min(j);
        } else {
            names.insert(at, name.clone());
        }
    }
}
