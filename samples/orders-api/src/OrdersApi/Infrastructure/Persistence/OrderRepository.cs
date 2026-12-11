using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.ChangeTracking;
using OrdersApi.Abstractions;
using OrdersApi.Domain;

namespace OrdersApi.Infrastructure.Persistence;

public class OrderRepository(OrdersDbContext db) : IOrderRepository
{
    public DbSet<Order> Table => db.Orders;

    public EntityEntry<Order> Track(Order order) => db.Orders.Add(order);

    public async Task<Order?> FindAsync(Guid orderId)
    {
        return await db.Orders
            .Include(order => order.Lines)
            .FirstOrDefaultAsync(order => order.Id == orderId);
    }

    public async Task<List<Order>> ListAsync(Guid tenantId, int skip, int take)
    {
        return await db.Orders
            .Include(order => order.Lines)
            .Where(order => order.TenantId == tenantId)
            .OrderByDescending(order => order.PlacedAt)
            .Skip(skip)
            .Take(take)
            .ToListAsync();
    }

    public Task SaveChangesAsync() => db.SaveChangesAsync();
}
