using Microsoft.EntityFrameworkCore;
using OrdersApi.Abstractions;
using OrdersApi.Domain;

namespace OrdersApi.Infrastructure.Persistence;

public class CustomerRepository(OrdersDbContext db) : ICustomerRepository
{
    public async Task<Customer?> FindAsync(Guid tenantId, Guid customerId)
    {
        return await db.Customers
            .FirstOrDefaultAsync(customer => customer.TenantId == tenantId && customer.Id == customerId);
    }

    public async Task<IReadOnlyDictionary<Guid, Customer>> FindManyAsync(
        Guid tenantId, IReadOnlyCollection<Guid> customerIds)
    {
        return await db.Customers
            .Where(customer => customer.TenantId == tenantId && customerIds.Contains(customer.Id))
            .ToDictionaryAsync(customer => customer.Id);
    }

    public async Task<IReadOnlyList<Customer>> ListAsync(Guid tenantId)
    {
        return await db.Customers
            .Where(customer => customer.TenantId == tenantId)
            .OrderBy(customer => customer.Name)
            .ToListAsync();
    }

    public async Task AddAsync(Customer customer)
    {
        db.Customers.Add(customer);
        await db.SaveChangesAsync();
    }

    public async Task RemoveAsync(Customer customer)
    {
        db.Customers.Remove(customer);
        await db.SaveChangesAsync();
    }

    public async Task SaveAsync(Customer customer)
    {
        db.Customers.Update(customer);
        await db.SaveChangesAsync();
    }
}
