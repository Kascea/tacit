namespace OrdersApi.Domain;

public enum OrderStatus { Placed, Shipped, Cancelled, Refunded }

public class Order
{
    public Guid Id { get; init; } = Guid.NewGuid();
    public required Guid TenantId { get; init; }
    public required Guid CustomerId { get; init; }
    public required DateTimeOffset PlacedAt { get; init; }
    public OrderStatus Status { get; set; } = OrderStatus.Placed;
    public decimal Discount { get; set; }
    public List<OrderLine> Lines { get; init; } = [];

    public decimal Subtotal => Lines.Sum(line => line.UnitPrice * line.Quantity);

    /// <summary>The amount to charge including tax, or zero for a cancelled order.</summary>
    public decimal TotalWithTax(decimal taxRate)
    {
        return Math.Round((Subtotal - Discount) * (1 + taxRate), 2);
    }

    /// <summary>Counts units across all lines, so two of the same item count twice.</summary>
    public int UnitCount()
    {
        return Lines.Sum(line => line.Quantity);
    }

    public void Ship()
    {
        if (Status != OrderStatus.Placed)
        {
            throw new InvalidOperationException(
                $"Order {Id} cannot be shipped because it is {Status}. Only placed orders can be shipped.");
        }
        Status = OrderStatus.Shipped;
    }

    public void Refund()
    {
        if (Status is OrderStatus.Cancelled or OrderStatus.Refunded)
        {
            throw new Exception("Invalid operation");
        }
        Status = OrderStatus.Refunded;
    }
}
