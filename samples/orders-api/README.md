# Orders API

An ASP.NET Core app on .NET 10 for trying Tacit's rules on realistic C#. It contains deliberate
mistakes, so do not copy code from it.

```sh
dotnet test                  # the app builds and its tests pass, mistakes included
cargo install --path ../..   # once, and after changing Tacit itself

tacit check                  # reads the key from ../../.env, sends this app's code to TypeSafe
tacit eval                   # checks every rule against its two labeled places
```

[tacit.yaml](tacit.yaml) holds the 29 rules, written the way a real project would write them. The
table lists the mistake planted for each rule, and a nearby place that is fine. The same labels
are the rules' `examples` in tacit.yaml, so `tacit eval` checks them; examples are never sent to the
model. The answers are not in the code: a comment such as `// BAD` would give the model the answer.

| Area | Rule | Should be reported | Should pass |
|---|---|---|---|
| Architecture | `thin-controllers` | `OrdersController.GetQuote` | `OrdersController.Place` |
| Architecture | `domain-logic-in-domain` | `OrderService.CancelAsync` | `OrderService.ShipAsync` |
| Architecture | `no-leaky-abstractions` | `IOrderRepository` | `ICustomerRepository` |
| Architecture | `one-reason-to-change` | `OrderReportService` | `ShippingCalculator` |
| Architecture | `right-home-for-code` | `InvoiceUploader` | `Order` |
| Reliability | `no-swallowed-failures` | `PaymentService.ChargeAsync` | `PaymentService.TrySendReceiptAsync` |
| Reliability | `meaningful-exceptions` | `Order.Refund` | `Order.Ship` |
| Reliability | `retries-are-safe` | `PaymentGateway.CaptureAsync` | `PaymentGateway.RefundAsync` |
| Reliability | `timeouts-on-outgoing-calls` | `WarehouseClient.ReserveAsync` | `WarehouseClient.ReleaseAsync` |
| Security | `authorization-matches-intent` | `CustomersController.Delete` | `RefundsController.Refund` |
| Security | `no-sensitive-data-in-logs` | `CustomersController.Create` | `OrdersController.Place` |
| Security | `input-validated-at-boundary` | `ImportsController.Download` | `ImportsController.Delete` |
| Security | `multi-tenant-safety` | `OrderRepository.FindAsync` | `CustomerRepository.FindAsync` |
| API design | `names-say-what-they-do` | `CustomerService.GetCustomerAsync` | `CustomerService.RenameCustomerAsync` |
| API design | `consistent-error-responses` | `RefundsController.Refund` | `RefundsController.GetRefund` |
| API design | `pagination-for-collections` | `CustomersController.List` | `OrdersController.List` |
| Intent | `comments-tell-the-truth` | `Order.TotalWithTax` | `Order.UnitCount` |
| Intent | `tests-test-the-claim` | `OrderTests.TotalWithTax_subtracts_the_discount_before_adding_tax` | `OrderTests.Ship_rejects_a_cancelled_order_and_leaves_it_cancelled` |
| Intent | `todos-are-actionable` | `ShippingCalculator.ShippingCost` | `OrderService.ShipAsync` |
| Intent | `stale-feature-flags` | `PricingService.DiscountFor` | `PricingService.RefundBatchSize` |
| Performance | `no-n-plus-one` | `OrderService.GetSummariesAsync` | `OrderService.GetOpenSummariesAsync` |
| Performance | `async-all-the-way` | `PricingService.TotalFor` | `PricingService.RatesForAsync` |
| Performance | `disposal-is-clear` | `OrderReportService.ExportCsvAsync` | `OrderReportService.ExportSkusAsync` |
| Conventions | `use-our-abstractions` | `OrderReportService.DeleteOldOrdersAsync` | `LocalFileStore.SaveAsync` |
| Conventions | `dependencies-are-injected` | `CustomerService.CloseAccountAsync` | `CustomerService.GetCustomerAsync` |
| Conventions | `domain-language` | `PurchaseItem` | `OrderLine` |
| Conventions | `log-level-too-severe` | `CustomersController.Get` | `PaymentService.RefundAsync` |
| Conventions | `log-level-too-mild` | `PaymentService.ChargeAsync` | `PaymentService.RefundAsync` |
| Conventions | `config-not-constants` | `ShippingCalculator.ShippingCost` | `ShippingCalculator.HandlingFee` |

**Not covered: "Breaking changes are intentional".** Judging it takes the old version of the code
next to the new one, and Tacit only sends the current version.
