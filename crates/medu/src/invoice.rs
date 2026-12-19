//! The invoice of a document as data, and the XML that programs read.
//!
//! The document gives what was sold to whom and at what price. All sums are
//! calculated here, in decimals and in the order the European standard
//! EN 16931 prescribes, so that they cannot contradict each other.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::Value;

use crate::decode::{Cx, Decode, Defs, OneOrMany};
use crate::format::{Decimal, MathError};
use crate::{keyword, object};

/// The codes that readers of invoices know, as of the lists EN 16931 names:
/// units of UN/ECE Recommendations 20 and 21, countries of ISO 3166,
/// currencies of ISO 4217 and kinds of electronic addresses (EAS).
const UNIT_CODES: &str = include_str!("codes/units.txt");
const COUNTRIES: &str = include_str!("codes/countries.txt");
const CURRENCIES: &str = include_str!("codes/currencies.txt");
const ADDRESSES: &str = include_str!("codes/addresses.txt");

fn listed(codes: &str, code: &str) -> bool {
    codes.split_ascii_whitespace().any(|c| c == code)
}

/// Above this, programs that read invoices no longer calculate exactly.
const MAX_SUM: f64 = 1e12;
/// The most lines. More make a file that cannot be embedded.
const MAX_LINES: usize = 15_000;

/// An exact number: money, a quantity or a rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exact(pub Decimal);

impl Default for Exact {
    fn default() -> Self {
        Self(Decimal::ZERO)
    }
}

impl Decode for Exact {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let number = match v {
            Value::Number(n) => Decimal::parse(&n.to_string())
                .or_else(|| n.as_f64().and_then(|f| Decimal::from_f64(f).ok())),
            Value::String(s) => Decimal::parse(s),
            _ => None,
        };
        match number {
            // Enough for any invoice, and room to calculate.
            Some(n) if n.to_f64().abs() < 1e15 => Some(Self(n)),
            Some(_) => {
                cx.error("the number is too large for an invoice", None);
                None
            }
            None => {
                cx.expected("a number such as 1234.5", v);
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        serde_json::json!({ "type": ["number", "string"] })
    }
}

keyword! {
    /// The rules an electronic invoice follows.
    pub enum InvoiceProfile {
        En16931 = "en16931",
        XRechnung = "xrechnung",
    }
}

keyword! {
    /// What kind of invoice it is.
    pub enum InvoiceKind {
        Invoice = "invoice",
        CreditNote = "credit-note",
        Correction = "correction",
        Partial = "partial",
        SelfBilled = "self-billed",
    }
}

keyword! {
    /// How value added tax applies.
    pub enum TaxCategory {
        Standard = "standard",
        Zero = "zero",
        Exempt = "exempt",
        ReverseCharge = "reverse-charge",
        IntraCommunity = "intra-community",
        Export = "export",
        Outside = "outside",
    }
}

impl TaxCategory {
    fn code(self) -> &'static str {
        match self {
            Self::Standard => "S",
            Self::Zero => "Z",
            Self::Exempt => "E",
            Self::ReverseCharge => "AE",
            Self::IntraCommunity => "K",
            Self::Export => "G",
            Self::Outside => "O",
        }
    }

    /// The code of the reason why there is no tax, where one code fits all.
    fn reason_code(self) -> Option<&'static str> {
        Some(match self {
            Self::ReverseCharge => "VATEX-EU-AE",
            Self::IntraCommunity => "VATEX-EU-IC",
            Self::Export => "VATEX-EU-G",
            Self::Outside => "VATEX-EU-O",
            _ => return None,
        })
    }
}

keyword! {
    /// How an invoice is paid.
    pub enum PaymentMeans {
        Transfer = "transfer",
        OtherTransfer = "other-transfer",
        DirectDebit = "direct-debit",
        Cash = "cash",
    }
}

object! {
    /// Whom to ask about an invoice.
    pub struct InvoiceContact {
        /// The person or department.
        pub name: Option<String>,
        /// The telephone number.
        pub phone: Option<String>,
        /// The address for e-mail.
        pub email: Option<String>,
    }
}

object! {
    /// A seller, a buyer or a place of delivery.
    pub struct InvoiceParty {
        /// The full name.
        pub name: String,
        /// A number the other side knows this one by, such as a customer number.
        pub id: Option<String>,
        /// The VAT number, such as "DE123456789".
        pub vat_id: Option<String>,
        /// The number at the local tax office.
        pub tax_number: Option<String>,
        /// The number in the register of companies.
        pub registration: Option<String>,
        /// Street and number.
        pub street: Option<String>,
        /// A second line of the address.
        pub extra: Option<String>,
        /// The postcode.
        pub postcode: Option<String>,
        /// The city.
        pub city: Option<String>,
        /// The country as two letters, such as "DE".
        pub country: String,
        /// Whom to ask.
        pub contact: InvoiceContact,
        /// Where electronic invoices go to or come from. By default the e-mail of the contact.
        pub electronic_address: Option<String>,
        /// What kind of address that is: "EM" for e-mail, "0204" for a Leitweg-ID, or another code of the list EAS.
        pub electronic_scheme: String = "EM".to_owned(),
    }
    required(name, country)
}

object! {
    /// A time from one day to another, both included.
    pub struct InvoicePeriod {
        /// The first day.
        pub start: String,
        /// The last day.
        pub end: String,
    }
    required(start, end)
}

object! {
    /// A line of an invoice.
    pub struct InvoiceItem {
        /// What was sold.
        pub name: String,
        /// More about it.
        pub description: Option<String>,
        /// The number of the article.
        pub number: Option<String>,
        /// How many or how much.
        pub quantity: Exact = Exact(Decimal::from_int(1)),
        /// What is counted: "piece", "hour", "day", "month", "year", "km", "m", "m2", "m3", "kg", "t", "l", "kwh", "flat", or a code of UN/ECE Recommendation 20. By default a unit without a name.
        pub unit: Option<String>,
        /// The price of one, without tax.
        pub price: Exact,
        /// The rate of the tax as a share: 0.19 for 19 %.
        pub tax_rate: Exact,
        /// How the tax applies. Everything but "standard" has the rate 0.
        pub tax_category: TaxCategory,
        /// An amount taken off the line.
        pub discount: Exact,
        /// Why it is taken off.
        pub discount_reason: String = "Discount".to_owned(),
        /// A remark.
        pub note: Option<String>,
    }
    required(name, price)
}

object! {
    /// An amount added to or taken off the whole invoice, without tax.
    pub struct InvoiceAdjustment {
        /// The amount, never below zero.
        pub amount: Exact,
        /// Why.
        pub reason: String,
        /// The rate of the tax as a share: 0.19 for 19 %.
        pub tax_rate: Exact,
        /// How the tax applies.
        pub tax_category: TaxCategory,
    }
    required(amount, reason)
}

object! {
    /// How an invoice is to be paid.
    pub struct InvoicePayment {
        /// The way: "transfer" within SEPA, "other-transfer", "direct-debit" or "cash".
        pub means: PaymentMeans,
        /// The account the money goes to.
        pub iban: Option<String>,
        /// The bank of the account.
        pub bic: Option<String>,
        /// Whose account it is.
        pub account_name: Option<String>,
        /// What the payer is to state. By default the number of the invoice.
        pub reference: Option<String>,
        /// The last day for the payment.
        pub due: Option<String>,
        /// The terms in words.
        pub terms: Option<String>,
        /// For a direct debit: the mandate.
        pub mandate: Option<String>,
        /// For a direct debit: the identifier of the creditor.
        pub creditor_id: Option<String>,
        /// For a direct debit: the account the money comes from.
        pub payer_iban: Option<String>,
    }
}

object! {
    /// An invoice as data.
    pub struct Invoice {
        /// The rules it follows: "en16931" for any company in Europe, or "xrechnung" as German authorities want it.
        pub profile: InvoiceProfile,
        /// The number of the invoice.
        pub number: String,
        /// The date of the invoice. By default the date in info.
        pub date: Option<String>,
        /// What kind of invoice it is. In a credit note amounts are above zero too.
        pub kind: InvoiceKind,
        /// The currency as three letters.
        pub currency: String = "EUR".to_owned(),
        /// Remarks on the whole invoice.
        pub notes: OneOrMany<String>,
        /// What the buyer wants to find on the invoice. For German authorities the Leitweg-ID.
        pub buyer_reference: Option<String>,
        /// The number of the order.
        pub order: Option<String>,
        /// The number of the contract.
        pub contract: Option<String>,
        /// The number of the invoice that this one corrects.
        pub corrects: Option<String>,
        /// Who sells.
        pub seller: InvoiceParty,
        /// Who buys.
        pub buyer: InvoiceParty,
        /// Where the goods went, if not to the buyer.
        pub deliver_to: Option<InvoiceParty>,
        /// The day of delivery.
        pub delivered: Option<String>,
        /// The time the invoice is for.
        pub period: Option<InvoicePeriod>,
        /// The lines.
        pub items: Vec<InvoiceItem>,
        /// What is taken off the whole invoice.
        pub discounts: Vec<InvoiceAdjustment>,
        /// What is added to the whole invoice, such as freight.
        pub charges: Vec<InvoiceAdjustment>,
        /// Why something is exempt from tax, in words.
        pub exemption: Option<String>,
        /// How it is to be paid.
        pub payment: Option<InvoicePayment>,
        /// What was paid already.
        pub paid: Exact,
        /// The sum with tax that the pages show. If it is given and the invoice comes to another sum, the document is refused.
        pub total: Option<Exact>,
    }
    required(number, seller, buyer, items)
}

/// Where the data of an electronic invoice come from.
#[derive(Debug, Clone, PartialEq)]
pub enum EInvoice {
    /// The name of a file handed over, or a data: address, with the XML.
    File(String),
    /// Data that Medu writes the XML from.
    Data(Box<Invoice>),
}

impl Decode for EInvoice {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::String(s) => Some(Self::File(s.clone())),
            Value::Object(_) => Invoice::decode(v, cx).map(|i| Self::Data(Box::new(i))),
            _ => {
                cx.expected("the name of an XML file or an object with the invoice", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        let invoice = Invoice::schema(defs);
        serde_json::json!({ "anyOf": [{ "type": "string" }, invoice] })
    }
}

/// The tax on everything with the same rate.
#[derive(Debug, Clone, PartialEq)]
struct Tax {
    category: TaxCategory,
    rate: Decimal,
    basis: Decimal,
    amount: Decimal,
}

/// The sums of an invoice.
#[derive(Debug, Clone, PartialEq)]
struct Sums {
    /// The net amount of each line.
    lines: Vec<Decimal>,
    items: Decimal,
    discounts: Decimal,
    charges: Decimal,
    basis: Decimal,
    taxes: Vec<Tax>,
    tax: Decimal,
    total: Decimal,
    due: Decimal,
}

impl Invoice {
    /// The sums, each rounded where the standard says so.
    fn sums(&self) -> Result<Sums, MathError> {
        let mut groups: BTreeMap<(&str, String), Tax> = BTreeMap::new();
        let mut add = |category: TaxCategory, rate: Decimal, amount: Decimal| {
            let group = groups
                .entry((category.code(), rate.to_string()))
                .or_insert(Tax {
                    category,
                    rate,
                    basis: Decimal::ZERO,
                    amount: Decimal::ZERO,
                });
            group.basis = group.basis.plus(amount)?;
            Ok(())
        };
        let mut lines = Vec::with_capacity(self.items.len());
        let mut items = Decimal::ZERO;
        for item in &self.items {
            let whole = item.quantity.0.times_rounded(item.price.0, 2)?;
            let line = whole.minus(item.discount.0)?;
            add(item.tax_category, item.tax_rate.0, line)?;
            items = items.plus(line)?;
            lines.push(line);
        }
        let (mut discounts, mut charges) = (Decimal::ZERO, Decimal::ZERO);
        for d in &self.discounts {
            add(d.tax_category, d.tax_rate.0, d.amount.0.negated())?;
            discounts = discounts.plus(d.amount.0)?;
        }
        for c in &self.charges {
            add(c.tax_category, c.tax_rate.0, c.amount.0)?;
            charges = charges.plus(c.amount.0)?;
        }
        let basis = items.minus(discounts)?.plus(charges)?;
        let mut tax = Decimal::ZERO;
        let mut taxes: Vec<Tax> = groups.into_values().collect();
        for t in &mut taxes {
            t.amount = t.basis.times_rounded(t.rate, 2)?;
            tax = tax.plus(t.amount)?;
        }
        let total = basis.plus(tax)?;
        Ok(Sums {
            lines,
            items,
            discounts,
            charges,
            basis,
            taxes,
            tax,
            total,
            due: total.minus(self.paid.0)?,
        })
    }

    /// Reports everything that a reader of the invoice would refuse.
    pub fn check(&self, cx: &mut Cx) {
        let strict = self.profile == InvoiceProfile::XRechnung;
        need(cx, "number", &self.number);
        if !listed(CURRENCIES, &self.currency) {
            cx.key("currency", |cx| {
                cx.error(
                    "this is no currency of today; write its three capital letters, such as \"EUR\"",
                    None,
                );
            });
        }
        for (key, date) in [("date", &self.date), ("delivered", &self.delivered)] {
            day(cx, key, date.as_deref());
        }
        if let Some(period) = &self.period {
            cx.key("period", |cx| {
                let good = day(cx, "start", Some(&period.start));
                if day(cx, "end", Some(&period.end))
                    && good
                    && period.start[..10] > period.end[..10]
                {
                    cx.error("the period ends before it starts", None);
                }
            });
        }

        let all = || {
            let items = self.items.iter().map(|i| i.tax_category);
            let more = self.discounts.iter().chain(&self.charges);
            items.chain(more.map(|a| a.tax_category))
        };
        let uses = |c: TaxCategory| all().any(|x| x == c);
        use TaxCategory as T;
        let (cross, outside) = (
            uses(T::ReverseCharge) || uses(T::IntraCommunity),
            uses(T::Outside),
        );

        cx.key("seller", |cx| {
            self.seller.check(cx, strict, true);
            let seller = &self.seller;
            if outside {
                if seller.vat_id.is_some() {
                    cx.key("vat_id", |cx| cx.error("with the tax category \"outside\" there is no VAT number; set tax_number", None));
                }
            } else if (uses(T::IntraCommunity) || uses(T::Export)) && filled(&seller.vat_id).is_none() {
                cx.error("a delivery to another country needs the vat_id of the seller", None);
            } else if filled(&seller.vat_id).is_none() && filled(&seller.tax_number).is_none() {
                cx.error("the seller needs a vat_id or a tax_number", None);
            }
            if filled(&seller.vat_id).is_none() && filled(&seller.registration).is_none() && filled(&seller.id).is_none() {
                cx.error("the seller needs a vat_id, a registration or an id to be told by", None);
            }
            if strict {
                cx.key("contact", |cx| {
                    for (key, value) in [("name", &seller.contact.name), ("phone", &seller.contact.phone), ("email", &seller.contact.email)] {
                        need(cx, key, value.as_deref().unwrap_or(""));
                    }
                });
            }
        });
        cx.key("buyer", |cx| {
            self.buyer.check(cx, strict, true);
            if cross && filled(&self.buyer.vat_id).is_none() {
                cx.error(
                    "where the buyer owes the tax, the buyer needs a vat_id",
                    None,
                );
            }
            if outside && self.buyer.vat_id.is_some() {
                cx.key("vat_id", |cx| {
                    cx.error(
                        "with the tax category \"outside\" there is no VAT number",
                        None,
                    )
                });
            }
        });
        if let Some(to) = &self.deliver_to {
            cx.key("deliver_to", |cx| to.check(cx, strict, false));
        }
        if uses(T::IntraCommunity) {
            if self.deliver_to.is_none() {
                cx.error(
                    "a delivery within the European Union needs deliver_to",
                    None,
                );
            }
            if self.delivered.is_none() && self.period.is_none() {
                cx.error(
                    "a delivery within the European Union needs delivered or period",
                    None,
                );
            }
        }
        if outside && all().any(|c| c != T::Outside) {
            cx.error(
                "the tax category \"outside\" cannot stand beside others on an invoice",
                None,
            );
        }
        if uses(T::Exempt) && self.exemption.as_deref().is_none_or(blank) {
            cx.error("say in exemption why no tax is due", None);
        }
        if strict {
            need(
                cx,
                "buyer_reference",
                self.buyer_reference.as_deref().unwrap_or(""),
            );
        }

        if self.items.is_empty() {
            cx.key("items", |cx| {
                cx.error("an invoice needs at least one line", None)
            });
        }
        if self.items.len() > MAX_LINES {
            cx.key("items", |cx| {
                cx.error(format!("an invoice has at most {MAX_LINES} lines"), None)
            });
            return;
        }
        for (i, item) in self.items.iter().enumerate() {
            let check = |cx: &mut Cx| {
                need(cx, "name", &item.name);
                tax(cx, item.tax_rate.0, item.tax_category);
                if item.price.0.is_negative() {
                    cx.key("price", |cx| {
                        cx.error(
                            "a price is never below zero; a negative quantity takes something back",
                            None,
                        )
                    });
                }
                cents(cx, "discount", item.discount.0);
                if !item.discount.0.is_zero() {
                    need(cx, "discount_reason", &item.discount_reason);
                }
                if let Some(unit) = &item.unit
                    && unit_code(unit).is_none()
                {
                    let hint = crate::decode::suggest(unit, &UNITS.map(|u| u.0));
                    cx.key("unit", |cx| cx.error("this unit is not known; give its code of UN/ECE Recommendation 20, such as \"HUR\" for hours", hint));
                }
            };
            cx.key("items", |cx| cx.index(i, check));
        }
        for (key, list) in [("discounts", &self.discounts), ("charges", &self.charges)] {
            for (i, a) in list.iter().enumerate() {
                cx.key(key, |cx| {
                    cx.index(i, |cx| {
                        need(cx, "reason", &a.reason);
                        tax(cx, a.tax_rate.0, a.tax_category);
                        cents(cx, "amount", a.amount.0);
                    });
                });
            }
        }
        cents(cx, "paid", self.paid.0);

        if let Some(p) = &self.payment {
            cx.key("payment", |cx| p.check(cx, strict));
        } else if strict {
            cx.error("an XRechnung says how it is to be paid; set payment", None);
        }
        match self.sums() {
            Err(e) => cx.error(format!("the sums cannot be calculated: {e}"), None),
            Ok(sums) => {
                let amounts = sums.lines.iter().chain([
                    &sums.items,
                    &sums.discounts,
                    &sums.charges,
                    &sums.total,
                    &sums.due,
                ]);
                if amounts.into_iter().any(|a| a.to_f64().abs() >= MAX_SUM) {
                    cx.error("the amounts are too large for an electronic invoice", None);
                }
                if let Some(total) = self.total
                    && total.0 != sums.total
                {
                    cx.key("total", |cx| cx.error(
                        format!("the pages show {}, but the invoice comes to {}: {} without tax and {} tax", total.0.fixed(2), sums.total.fixed(2), sums.basis.fixed(2), sums.tax.fixed(2)),
                        Some("the tax is calculated once from the sum of all lines with the same rate, not for each line".into()),
                    ));
                }
                let terms = self
                    .payment
                    .as_ref()
                    .is_some_and(|p| p.due.is_some() || filled(&p.terms).is_some());
                if !terms && !sums.due.is_negative() && !sums.due.is_zero() {
                    cx.error(
                        "say when it is to be paid: set due or terms in payment",
                        None,
                    );
                }
            }
        }
    }

    /// The invoice as UN/CEFACT XML. `date` is the date of the document, for
    /// an invoice without one of its own.
    pub fn xml(&self, date: Option<&str>) -> Result<String, MathError> {
        let sums = self.sums()?;
        let mut x = Xml(String::with_capacity(4096 + self.items.len() * 900));
        x.0.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        x.0.push_str(concat!(
            "<rsm:CrossIndustryInvoice",
            " xmlns:rsm=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\"",
            " xmlns:ram=\"urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100\"",
            " xmlns:udt=\"urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100\">",
        ));
        x.within("rsm:ExchangedDocumentContext", |x| {
            let guideline = match self.profile {
                InvoiceProfile::En16931 => "urn:cen.eu:en16931:2017",
                InvoiceProfile::XRechnung => {
                    x.within(
                        "ram:BusinessProcessSpecifiedDocumentContextParameter",
                        |x| {
                            x.text("ram:ID", "urn:fdc:peppol.eu:2017:poacc:billing:01:1.0");
                        },
                    );
                    "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0"
                }
            };
            x.within("ram:GuidelineSpecifiedDocumentContextParameter", |x| {
                x.text("ram:ID", guideline);
            });
        });
        x.within("rsm:ExchangedDocument", |x| {
            x.text("ram:ID", &self.number);
            x.text(
                "ram:TypeCode",
                match self.kind {
                    InvoiceKind::Invoice => "380",
                    InvoiceKind::CreditNote => "381",
                    InvoiceKind::Correction => "384",
                    InvoiceKind::Partial => "326",
                    InvoiceKind::SelfBilled => "389",
                },
            );
            x.day("ram:IssueDateTime", self.date.as_deref().or(date));
            for note in &self.notes.0 {
                x.inside("ram:IncludedNote", "ram:Content", Some(note));
            }
        });
        x.within("rsm:SupplyChainTradeTransaction", |x| {
            for (i, (item, net)) in self.items.iter().zip(&sums.lines).enumerate() {
                x.item(i + 1, item, *net);
            }
            x.within("ram:ApplicableHeaderTradeAgreement", |x| {
                x.maybe("ram:BuyerReference", self.buyer_reference.as_deref());
                x.party("ram:SellerTradeParty", &self.seller, true);
                x.party("ram:BuyerTradeParty", &self.buyer, true);
                for (name, id) in [
                    ("ram:BuyerOrderReferencedDocument", &self.order),
                    ("ram:ContractReferencedDocument", &self.contract),
                ] {
                    x.inside(name, "ram:IssuerAssignedID", id.as_deref());
                }
            });
            x.within("ram:ApplicableHeaderTradeDelivery", |x| {
                if let Some(to) = &self.deliver_to {
                    x.party("ram:ShipToTradeParty", to, false);
                }
                if self.delivered.is_some() {
                    x.within("ram:ActualDeliverySupplyChainEvent", |x| {
                        x.day("ram:OccurrenceDateTime", self.delivered.as_deref());
                    });
                }
            });
            x.within("ram:ApplicableHeaderTradeSettlement", |x| {
                self.settlement(x, &sums)
            });
        });
        x.0.push_str("</rsm:CrossIndustryInvoice>\n");
        Ok(x.0)
    }

    fn settlement(&self, x: &mut Xml, sums: &Sums) {
        let payment = self.payment.as_ref();
        let debit = payment.filter(|p| p.means == PaymentMeans::DirectDebit);
        x.maybe(
            "ram:CreditorReferenceID",
            debit.and_then(|p| p.creditor_id.as_deref()),
        );
        let reference = payment
            .and_then(|p| filled(&p.reference))
            .unwrap_or(&self.number);
        x.text("ram:PaymentReference", reference);
        x.text("ram:InvoiceCurrencyCode", &self.currency);
        if let Some(p) = payment {
            x.within("ram:SpecifiedTradeSettlementPaymentMeans", |x| {
                x.text(
                    "ram:TypeCode",
                    match p.means {
                        PaymentMeans::Transfer => "58",
                        PaymentMeans::OtherTransfer => "30",
                        PaymentMeans::DirectDebit => "59",
                        PaymentMeans::Cash => "10",
                    },
                );
                if let Some(iban) = debit.and_then(|p| p.payer_iban.as_deref()) {
                    x.within("ram:PayerPartyDebtorFinancialAccount", |x| {
                        x.text("ram:IBANID", &without_spaces(iban));
                    });
                }
                if debit.is_none()
                    && let Some(iban) = &p.iban
                {
                    x.within("ram:PayeePartyCreditorFinancialAccount", |x| {
                        x.text("ram:IBANID", &without_spaces(iban));
                        x.maybe("ram:AccountName", p.account_name.as_deref());
                    });
                    if let Some(bic) = p.bic.as_ref().filter(|bic| !blank(bic)) {
                        x.within("ram:PayeeSpecifiedCreditorFinancialInstitution", |x| {
                            x.text("ram:BICID", &without_spaces(bic));
                        });
                    }
                }
            });
        }
        for t in &sums.taxes {
            x.within("ram:ApplicableTradeTax", |x| {
                x.text("ram:CalculatedAmount", &t.amount.fixed(2));
                x.text("ram:TypeCode", "VAT");
                if t.category == TaxCategory::Exempt {
                    x.maybe("ram:ExemptionReason", self.exemption.as_deref());
                }
                x.text("ram:BasisAmount", &t.basis.fixed(2));
                x.text("ram:CategoryCode", t.category.code());
                x.maybe("ram:ExemptionReasonCode", t.category.reason_code());
                // The German rules want a rate here even outside of the tax.
                x.percent(t.rate);
            });
        }
        if let Some(period) = &self.period {
            x.within("ram:BillingSpecifiedPeriod", |x| {
                x.day("ram:StartDateTime", Some(&period.start));
                x.day("ram:EndDateTime", Some(&period.end));
            });
        }
        for (charge, list) in [(false, &self.discounts), (true, &self.charges)] {
            for a in list {
                x.adjustment(
                    charge,
                    a.amount.0,
                    &a.reason,
                    Some((a.tax_category, a.tax_rate.0)),
                );
            }
        }
        if let Some(p) = payment
            && (filled(&p.terms).is_some() || p.due.is_some() || debit.is_some())
        {
            x.within("ram:SpecifiedTradePaymentTerms", |x| {
                match filled(&p.terms) {
                    // Terms for programs, such as "#SKONTO#TAGE=14#PROZENT=2.00#",
                    // stand in lines that all have an end.
                    Some(terms) if terms.lines().any(|l| l.trim().starts_with('#')) => {
                        x.within("ram:Description", |x| {
                            for line in terms.lines().filter(|l| !blank(l)) {
                                x.escaped(line);
                                x.0.push('\n');
                            }
                        });
                    }
                    terms => x.maybe("ram:Description", terms),
                }
                if p.due.is_some() {
                    x.day("ram:DueDateDateTime", p.due.as_deref());
                }
                x.maybe(
                    "ram:DirectDebitMandateID",
                    debit.and_then(|p| p.mandate.as_deref()),
                );
            });
        }
        x.within("ram:SpecifiedTradeSettlementHeaderMonetarySummation", |x| {
            x.text("ram:LineTotalAmount", &sums.items.fixed(2));
            if !self.charges.is_empty() {
                x.text("ram:ChargeTotalAmount", &sums.charges.fixed(2));
            }
            if !self.discounts.is_empty() {
                x.text("ram:AllowanceTotalAmount", &sums.discounts.fixed(2));
            }
            x.text("ram:TaxBasisTotalAmount", &sums.basis.fixed(2));
            x.with(
                "ram:TaxTotalAmount",
                "currencyID",
                &self.currency,
                &sums.tax.fixed(2),
            );
            x.text("ram:GrandTotalAmount", &sums.total.fixed(2));
            if !self.paid.0.is_zero() {
                x.text("ram:TotalPrepaidAmount", &self.paid.0.fixed(2));
            }
            x.text("ram:DuePayableAmount", &sums.due.fixed(2));
        });
        x.inside(
            "ram:InvoiceReferencedDocument",
            "ram:IssuerAssignedID",
            self.corrects.as_deref(),
        );
    }
}

impl InvoiceParty {
    /// `reached` says whether the invoice comes from or goes to this party.
    fn check(&self, cx: &mut Cx, strict: bool, reached: bool) {
        need(cx, "name", &self.name);
        if !listed(COUNTRIES, &self.country) {
            let hint = (self.country == "UK").then(|| "the United Kingdom is \"GB\"".to_owned());
            cx.key("country", |cx| {
                cx.error(
                    "this is no country; write its two capital letters, such as \"DE\"",
                    hint,
                );
            });
        }
        if let Some(id) = &self.vat_id {
            let id = without_spaces(id);
            let good = id.len() > 4
                && id.len() <= 14
                && id
                    .get(..2)
                    .is_some_and(|c| c == "EL" || listed(COUNTRIES, c))
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'*');
            if !good {
                cx.key("vat_id", |cx| {
                    cx.error("a VAT number begins with the letters of its country, such as \"DE123456789\"", None);
                });
            }
        }
        if filled(&self.electronic_address).is_some() && !listed(ADDRESSES, &self.electronic_scheme)
        {
            cx.key("electronic_scheme", |cx| {
                cx.error(
                    "this kind of address is not in the list EAS; \"EM\" is e-mail, \"0204\" a Leitweg-ID",
                    None,
                );
            });
        }
        if strict {
            for (key, value) in [("postcode", &self.postcode), ("city", &self.city)] {
                need(cx, key, value.as_deref().unwrap_or(""));
            }
            if reached && self.electronic().is_none() {
                cx.error(
                    "an XRechnung needs electronic_address, or the email of the contact",
                    None,
                );
            }
        }
    }

    fn electronic(&self) -> Option<&str> {
        let own = self.electronic_address.as_deref();
        let mail = || {
            self.contact
                .email
                .as_deref()
                .filter(|_| self.electronic_scheme == "EM")
        };
        own.or_else(mail).filter(|a| !blank(a))
    }
}

impl InvoicePayment {
    fn check(&self, cx: &mut Cx, strict: bool) {
        let mut lines = self.terms.iter().flat_map(|t| t.lines()).map(str::trim);
        if strict && lines.any(|l| l.starts_with('#') && !discount_line(l)) {
            cx.key("terms", |cx| {
                cx.error(
                    "a line of an XRechnung that begins with \"#\" is a discount for programs",
                    Some("write it as \"#SKONTO#TAGE=14#PROZENT=2.00#\"".into()),
                )
            });
        }
        day(cx, "due", self.due.as_deref());
        for (key, iban) in [("iban", &self.iban), ("payer_iban", &self.payer_iban)] {
            if let Some(iban) = iban
                && !iban_is_valid(&without_spaces(iban))
            {
                cx.key(key, |cx| {
                    cx.error(
                        "this IBAN is not right: its check digits do not match",
                        None,
                    )
                });
            }
        }
        if let Some(bic) = self.bic.as_ref().filter(|bic| !blank(bic)) {
            let bic = without_spaces(bic);
            if !matches!(bic.len(), 8 | 11)
                || !bic
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                cx.key("bic", |cx| {
                    cx.error("a BIC has 8 or 11 capital letters and digits", None)
                });
            }
        }
        let missing =
            |key: &str, cx: &mut Cx| cx.error(format!("this way of paying needs {key}"), None);
        match self.means {
            PaymentMeans::Transfer | PaymentMeans::OtherTransfer if self.iban.is_none() => {
                missing("iban", cx)
            }
            PaymentMeans::DirectDebit => {
                for (key, value) in [
                    ("mandate", &self.mandate),
                    ("creditor_id", &self.creditor_id),
                    ("payer_iban", &self.payer_iban),
                ] {
                    if value.as_deref().is_none_or(blank) {
                        missing(key, cx);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether a line says a discount for early payment as XRechnung wants it:
/// `#SKONTO#TAGE=14#PROZENT=2.00#`, with `BASISBETRAG=100.00#` if need be.
fn discount_line(line: &str) -> bool {
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let exact = |t: &str| {
        t.split_once('.')
            .is_some_and(|(whole, part)| digits(whole) && part.len() == 2 && digits(part))
    };
    let Some(rest) = line
        .strip_prefix("#SKONTO#TAGE=")
        .and_then(|l| l.strip_suffix('#'))
    else {
        return false;
    };
    let mut parts = rest.split('#');
    parts.next().is_some_and(digits)
        && parts
            .next()
            .and_then(|p| p.strip_prefix("PROZENT="))
            .is_some_and(exact)
        && parts.next().is_none_or(|p| {
            p.strip_prefix("BASISBETRAG=")
                .is_some_and(|p| exact(p.strip_prefix('-').unwrap_or(p)))
        })
        && parts.next().is_none()
}

/// Whether nothing of a text would be seen in the XML.
fn blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || !in_xml(c))
}

/// Whether XML can hold a character.
fn in_xml(c: char) -> bool {
    matches!(c, '\n' | '\t') || !(c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
}

/// Reports a text that is missing.
fn need(cx: &mut Cx, key: &str, value: &str) {
    if blank(value) {
        cx.key(key, |cx| cx.error(format!("the invoice needs {key}"), None));
    }
}

/// Reports a date that is none, and says whether it is one.
fn day(cx: &mut Cx, key: &str, date: Option<&str>) -> bool {
    let good = date.is_none_or(crate::export::pdf::date_is_valid);
    if !good {
        cx.key(key, |cx| {
            cx.error("this is not a date; write 2026-01-31", None)
        });
    }
    good
}

/// Reports an amount that is below zero or has parts of a cent.
fn cents(cx: &mut Cx, key: &str, amount: Decimal) {
    if amount.is_negative() || amount.round(2) != amount {
        cx.key(key, |cx| {
            cx.error(
                "the amount has to be zero or more, with two decimal places at most",
                None,
            )
        });
    }
}

/// Reports a rate that does not go with the kind of tax.
fn tax(cx: &mut Cx, rate: Decimal, category: TaxCategory) {
    let problem = if rate.is_negative() || rate.to_f64() >= 1.0 {
        "the rate is a share: write 0.19 for 19 %"
    } else if category == TaxCategory::Standard && rate.is_zero() {
        "set the tax_rate, such as 0.19, or say in tax_category why there is no tax"
    } else if category != TaxCategory::Standard && !rate.is_zero() {
        "only the tax category \"standard\" has a rate"
    } else {
        return;
    };
    cx.key("tax_rate", |cx| cx.error(problem, None));
}

/// Names for the units used most, and their codes.
const UNITS: [(&str, &str); 15] = [
    ("piece", "H87"),
    ("hour", "HUR"),
    ("day", "DAY"),
    ("week", "WEE"),
    ("month", "MON"),
    ("year", "ANN"),
    ("km", "KMT"),
    ("m", "MTR"),
    ("m2", "MTK"),
    ("m3", "MTQ"),
    ("kg", "KGM"),
    ("t", "TNE"),
    ("l", "LTR"),
    ("kwh", "KWH"),
    ("flat", "LS"),
];

fn unit_code(unit: &str) -> Option<&str> {
    if let Some((_, code)) = UNITS.iter().find(|(name, _)| *name == unit) {
        return Some(code);
    }
    listed(UNIT_CODES, unit).then_some(unit)
}

fn without_spaces(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Whether the check digits of an account are right (ISO 13616).
fn iban_is_valid(iban: &str) -> bool {
    let b = iban.as_bytes();
    if !(15..=34).contains(&b.len())
        || !b
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        || !b[..2].iter().all(u8::is_ascii_uppercase)
        || !b[2..4].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let rest = b[4..].iter().chain(&b[..4]).fold(0_u32, |rest, c| match c {
        b'0'..=b'9' => (rest * 10 + u32::from(c - b'0')) % 97,
        _ => (rest * 100 + u32::from(c - b'A') + 10) % 97,
    });
    rest == 1
}

/// A text that is there and not blank.
fn filled(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|t| !blank(t))
}

/// XML as it is written.
struct Xml(String);

impl Xml {
    fn within(&mut self, name: &str, f: impl FnOnce(&mut Self)) {
        let _ = write!(self.0, "<{name}>");
        f(self);
        let _ = write!(self.0, "</{name}>");
    }

    fn escaped(&mut self, text: &str) {
        for c in text.trim().chars() {
            match c {
                '&' => self.0.push_str("&amp;"),
                '<' => self.0.push_str("&lt;"),
                '>' => self.0.push_str("&gt;"),
                '"' => self.0.push_str("&quot;"),
                c if in_xml(c) => self.0.push(c),
                _ => {}
            }
        }
    }

    fn text(&mut self, name: &str, text: &str) {
        self.within(name, |x| x.escaped(text));
    }

    fn maybe(&mut self, name: &str, text: Option<&str>) {
        if let Some(text) = text.filter(|t| !blank(t)) {
            self.text(name, text);
        }
    }

    /// A text in an element in another, if there is a text.
    fn inside(&mut self, outer: &str, name: &str, text: Option<&str>) {
        if let Some(text) = text.filter(|t| !blank(t)) {
            self.within(outer, |x| x.text(name, text));
        }
    }

    fn with(&mut self, name: &str, key: &str, value: &str, text: &str) {
        let _ = write!(self.0, "<{name} {key}=\"");
        self.escaped(value);
        self.0.push_str("\">");
        self.escaped(text);
        let _ = write!(self.0, "</{name}>");
    }

    fn day(&mut self, name: &str, date: Option<&str>) {
        let digits: String = date
            .unwrap_or("")
            .chars()
            .take(10)
            .filter(char::is_ascii_digit)
            .collect();
        self.within(name, |x| {
            x.with("udt:DateTimeString", "format", "102", &digits)
        });
    }

    fn rate(&mut self, category: TaxCategory, rate: Decimal) {
        // Outside of the tax there is not even a rate of zero.
        if category != TaxCategory::Outside {
            self.percent(rate);
        }
    }

    fn percent(&mut self, rate: Decimal) {
        let percent = rate.times(Decimal::from_int(100)).unwrap_or(rate);
        self.text("ram:RateApplicablePercent", &percent.to_string());
    }

    fn adjustment(
        &mut self,
        charge: bool,
        amount: Decimal,
        reason: &str,
        tax: Option<(TaxCategory, Decimal)>,
    ) {
        self.within("ram:SpecifiedTradeAllowanceCharge", |x| {
            x.within("ram:ChargeIndicator", |x| {
                x.text("udt:Indicator", if charge { "true" } else { "false" });
            });
            x.text("ram:ActualAmount", &amount.fixed(2));
            x.text("ram:Reason", reason);
            if let Some((category, rate)) = tax {
                x.within("ram:CategoryTradeTax", |x| {
                    x.text("ram:TypeCode", "VAT");
                    x.text("ram:CategoryCode", category.code());
                    x.rate(category, rate);
                });
            }
        });
    }

    fn party(&mut self, name: &str, p: &InvoiceParty, whole: bool) {
        self.within(name, |x| {
            x.maybe("ram:ID", p.id.as_deref());
            x.text("ram:Name", &p.name);
            if whole {
                x.inside(
                    "ram:SpecifiedLegalOrganization",
                    "ram:ID",
                    p.registration.as_deref(),
                );
            }
            let c = &p.contact;
            if whole
                && [&c.name, &c.phone, &c.email]
                    .into_iter()
                    .any(|t| filled(t).is_some())
            {
                x.within("ram:DefinedTradeContact", |x| {
                    x.maybe("ram:PersonName", c.name.as_deref());
                    x.inside(
                        "ram:TelephoneUniversalCommunication",
                        "ram:CompleteNumber",
                        c.phone.as_deref(),
                    );
                    x.inside(
                        "ram:EmailURIUniversalCommunication",
                        "ram:URIID",
                        c.email.as_deref(),
                    );
                });
            }
            x.within("ram:PostalTradeAddress", |x| {
                x.maybe("ram:PostcodeCode", p.postcode.as_deref());
                x.maybe("ram:LineOne", p.street.as_deref());
                x.maybe("ram:LineTwo", p.extra.as_deref());
                x.maybe("ram:CityName", p.city.as_deref());
                x.text("ram:CountryID", &p.country);
            });
            if !whole {
                return;
            }
            if let Some(address) = p.electronic() {
                x.within("ram:URIUniversalCommunication", |x| {
                    x.with("ram:URIID", "schemeID", &p.electronic_scheme, address);
                });
            }
            for (scheme, id) in [("FC", &p.tax_number), ("VA", &p.vat_id)] {
                if let Some(id) = filled(id) {
                    let id = if scheme == "VA" {
                        without_spaces(id)
                    } else {
                        id.to_owned()
                    };
                    x.within("ram:SpecifiedTaxRegistration", |x| {
                        x.with("ram:ID", "schemeID", scheme, &id)
                    });
                }
            }
        });
    }

    fn item(&mut self, number: usize, item: &InvoiceItem, net: Decimal) {
        self.within("ram:IncludedSupplyChainTradeLineItem", |x| {
            x.within("ram:AssociatedDocumentLineDocument", |x| {
                x.text("ram:LineID", &number.to_string());
                if let Some(note) = &item.note {
                    x.inside("ram:IncludedNote", "ram:Content", Some(note));
                }
            });
            x.within("ram:SpecifiedTradeProduct", |x| {
                x.maybe("ram:SellerAssignedID", item.number.as_deref());
                x.text("ram:Name", &item.name);
                x.maybe("ram:Description", item.description.as_deref());
            });
            x.within("ram:SpecifiedLineTradeAgreement", |x| {
                x.within("ram:NetPriceProductTradePrice", |x| {
                    x.text("ram:ChargeAmount", &item.price.0.to_string());
                });
            });
            x.within("ram:SpecifiedLineTradeDelivery", |x| {
                let unit = item.unit.as_deref().and_then(unit_code).unwrap_or("C62");
                x.with(
                    "ram:BilledQuantity",
                    "unitCode",
                    unit,
                    &item.quantity.0.to_string(),
                );
            });
            x.within("ram:SpecifiedLineTradeSettlement", |x| {
                x.within("ram:ApplicableTradeTax", |x| {
                    x.text("ram:TypeCode", "VAT");
                    x.text("ram:CategoryCode", item.tax_category.code());
                    x.rate(item.tax_category, item.tax_rate.0);
                });
                if !item.discount.0.is_zero() {
                    x.adjustment(false, item.discount.0, &item.discount_reason, None);
                }
                x.within("ram:SpecifiedTradeSettlementLineMonetarySummation", |x| {
                    x.text("ram:LineTotalAmount", &net.fixed(2));
                });
            });
        });
    }
}
