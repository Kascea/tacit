# Orders API

An ASP.NET Core app on .NET 10 for trying Tacit's rules on realistic C#. It contains deliberate
mistakes, so do not copy code from it.

```sh
dotnet test                  # the app builds and its tests pass, mistakes included
cargo build                  # once, from the repository root

set -a; . ../../.env; set +a # TYPESAFE_API_KEY and TYPESAFE_BASE_URL
../../target/debug/tacit     # from this folder; sends this app's code to TypeSafe
../../target/debug/tacit eval # only the labeled places below, compared with their labels
```

[tacit.yaml](tacit.yaml) holds the 28 rules. Each names a method or type that should be reported
and one that should pass (`examples`). Those labels are only in tacit.yaml: a comment such as
`// BAD` in the code would give the model the answer.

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
| Conventions | `domain-language` | `PurchaseItem` | `OrderLine` |
| Conventions | `log-level-too-severe` | `CustomersController.Get` | `PaymentService.RefundAsync` |
| Conventions | `log-level-too-mild` | `PaymentService.ChargeAsync` | `PaymentService.RefundAsync` |
| Conventions | `config-not-constants` | `ShippingCalculator.ShippingCost` | `ShippingCalculator.HandlingFee` |

**Not covered: "Breaking changes are intentional".** Judging it takes the old version of the code
next to the new one, and Tacit only sends the current version.
