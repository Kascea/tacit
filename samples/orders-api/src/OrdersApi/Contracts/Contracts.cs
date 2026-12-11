using System.ComponentModel.DataAnnotations;

namespace OrdersApi.Contracts;

public record PurchaseItem(
    [Required] string Sku,
    [Range(1, 1000)] int Quantity,
    [Range(0.01, 100_000)] decimal UnitPrice);

public record PlaceOrderRequest(
    Guid CustomerId,
    [Required, MinLength(1), MaxLength(100)] IReadOnlyList<PurchaseItem> Items);

public record OrderSummary(Guid OrderId, string CustomerName, string Status, decimal Total);

public record CreateCustomerRequest(
    [Required, StringLength(200)] string Name,
    [Required, EmailAddress] string Email);

public record Quote(decimal Subtotal, decimal Discount, decimal Total);
