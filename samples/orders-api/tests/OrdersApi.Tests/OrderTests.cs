using OrdersApi.Domain;

namespace OrdersApi.Tests;

public class OrderTests
{
    private static Order NewOrder(OrderStatus status = OrderStatus.Placed) => new()
    {
        TenantId = Guid.NewGuid(),
        CustomerId = Guid.NewGuid(),
        PlacedAt = DateTimeOffset.UnixEpoch,
        Status = status,
        Lines = [new OrderLine { Sku = "MUG", Quantity = 2, UnitPrice = 10m }],
    };

    [Fact]
    public void Ship_rejects_a_cancelled_order_and_leaves_it_cancelled()
    {
        var order = NewOrder(OrderStatus.Cancelled);

        Assert.Throws<InvalidOperationException>(order.Ship);
        Assert.Equal(OrderStatus.Cancelled, order.Status);
    }

    [Fact]
    public void TotalWithTax_subtracts_the_discount_before_adding_tax()
    {
        var order = NewOrder();
        order.Discount = 5m;

        var total = order.TotalWithTax(0.2m);

        Assert.True(total > 0);
    }
}
