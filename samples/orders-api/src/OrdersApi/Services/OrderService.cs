using OrdersApi.Abstractions;
using OrdersApi.Contracts;
using OrdersApi.Domain;

namespace OrdersApi.Services;

public class OrderService(
    IOrderRepository orders,
    ICustomerRepository customers,
    IWarehouse warehouse,
    IClock clock)
{
    public async Task<Order> PlaceAsync(Guid tenantId, PlaceOrderRequest request)
    {
        var order = new Order { TenantId = tenantId, CustomerId = request.CustomerId, PlacedAt = clock.UtcNow };
        foreach (var item in request.Items)
        {
            order.Lines.Add(new OrderLine { Sku = item.Sku, Quantity = item.Quantity, UnitPrice = item.UnitPrice });
        }
        orders.Track(order);
        await orders.SaveChangesAsync();
        return order;
    }

    public async Task CancelAsync(Order order)
    {
        if (order.Status == OrderStatus.Shipped || order.Status == OrderStatus.Refunded)
        {
            throw new InvalidOperationException($"Order {order.Id} is {order.Status} and can no longer be cancelled.");
        }
        if (order.PlacedAt < clock.UtcNow.AddDays(-14) && order.Discount > 0)
        {
            throw new InvalidOperationException($"Order {order.Id} was discounted and is past its 14-day cancellation window.");
        }
        order.Status = OrderStatus.Cancelled;
        await orders.SaveChangesAsync();
    }

    public async Task ShipAsync(Order order)
    {
        order.Ship();
        // TODO(shipping team): Reserve all lines in one call once the warehouse supports batches, because a failure halfway leaves stock reserved.
        foreach (var line in order.Lines)
        {
            await warehouse.ReserveAsync(line.Sku, line.Quantity);
        }
        await orders.SaveChangesAsync();
    }

    public async Task<List<OrderSummary>> GetSummariesAsync(Guid tenantId, int skip, int take)
    {
        var summaries = new List<OrderSummary>();
        foreach (var order in await orders.ListAsync(tenantId, skip, take))
        {
            var customer = await customers.FindAsync(tenantId, order.CustomerId);
            summaries.Add(new OrderSummary(order.Id, customer?.Name ?? "Unknown", order.Status.ToString(), order.Subtotal));
        }
        return summaries;
    }

    public async Task<List<OrderSummary>> GetOpenSummariesAsync(Guid tenantId, int skip, int take)
    {
        var page = await orders.ListAsync(tenantId, skip, take);
        var names = await customers.FindManyAsync(tenantId, page.Select(order => order.CustomerId).Distinct().ToList());
        var summaries = new List<OrderSummary>();
        foreach (var order in page.Where(order => order.Status == OrderStatus.Placed))
        {
            var name = names.TryGetValue(order.CustomerId, out var customer) ? customer.Name : "Unknown";
            summaries.Add(new OrderSummary(order.Id, name, order.Status.ToString(), order.Subtotal));
        }
        return summaries;
    }
}
