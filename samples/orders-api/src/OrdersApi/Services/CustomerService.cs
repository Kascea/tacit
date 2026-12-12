using OrdersApi.Abstractions;
using OrdersApi.Domain;
using OrdersApi.Infrastructure;

namespace OrdersApi.Services;

public class CustomerService(ICustomerRepository customers, IEmailSender email)
{
    public async Task<Customer> GetCustomerAsync(Guid tenantId, Guid customerId, string fallbackEmail)
    {
        var customer = await customers.FindAsync(tenantId, customerId);
        if (customer is null)
        {
            customer = new Customer { Id = customerId, TenantId = tenantId, Name = fallbackEmail, Email = fallbackEmail };
            await customers.AddAsync(customer);
            await email.SendAsync(fallbackEmail, "Welcome", "Your account is ready.");
        }
        return customer;
    }

    public async Task RenameCustomerAsync(Customer customer, string name)
    {
        customer.Name = name.Trim();
        await customers.SaveAsync(customer);
    }

    public async Task CloseAccountAsync(Customer customer)
    {
        await customers.RemoveAsync(customer);
        var mailer = new PickupFolderEmailSender(new LocalFileStore("outbox"));
        await mailer.SendAsync(customer.Email, "Account closed", "Your account has been closed.");
    }
}
