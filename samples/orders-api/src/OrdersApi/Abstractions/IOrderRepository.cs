using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.ChangeTracking;
using OrdersApi.Domain;

namespace OrdersApi.Abstractions;

public interface IOrderRepository
{
    DbSet<Order> Table { get; }
    EntityEntry<Order> Track(Order order);
    Task<Order?> FindAsync(Guid orderId);
    Task<List<Order>> ListAsync(Guid tenantId, int skip, int take);
    Task SaveChangesAsync();
}
