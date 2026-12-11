using OrdersApi.Domain;

namespace OrdersApi.Abstractions;

public interface ICustomerRepository
{
    Task<Customer?> FindAsync(Guid tenantId, Guid customerId);
    Task<IReadOnlyDictionary<Guid, Customer>> FindManyAsync(Guid tenantId, IReadOnlyCollection<Guid> customerIds);
    Task<IReadOnlyList<Customer>> ListAsync(Guid tenantId);
    Task AddAsync(Customer customer);
    Task RemoveAsync(Customer customer);
    Task SaveAsync(Customer customer);
}
