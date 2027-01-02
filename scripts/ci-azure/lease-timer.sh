#!/bin/bash
# The timer in Azure that ends a CI VM's lease (scripts/ci-azure/vm.sh, docs/ci.md): a consumption Logic App, every 15 minutes, as its own identity, whose
# role can read and deallocate this one VM. It deallocates the VM when the VM runs and the time in its tag bp-ci-until has passed, or the tag is missing. It
# needs neither the desktop nor the VM. Cost: about 2,900 runs a month of three actions, cents.   lease-timer.sh GROUP VM LOCATION
set -euo pipefail
rg=$1 vm=$2 loc=$3; app=$vm-lease
vmid=$(az vm show -g "$rg" -n "$vm" --query id -o tsv); sub=$(az account show --query id -o tsv)
body=$(python3 -I - "$vmid" "$loc" <<'PY'
import json, sys
vm, loc = "https://management.azure.com" + sys.argv[1], sys.argv[2]
who = {"type": "ManagedServiceIdentity", "audience": "https://management.azure.com/"}
def http(method, url, after=None):
    return {"type": "Http", "inputs": {"method": method, "uri": url, "authentication": who}, "runAfter": after or {}}
off = http("POST", vm + "/deallocate?api-version=2024-07-01")
off["operationOptions"] = "DisableAsyncPattern"
running = "@contains(string(body('state')?['statuses']), 'PowerState/running')"
late = "@lessOrEquals(ticks(coalesce(body('vm')?['tags']?['bp-ci-until'], '2000-01-01T00:00:00Z')), ticks(utcNow()))"
stopped = "@contains(string(body('state')?['statuses']), 'PowerState/stopped')"
print(json.dumps({"location": loc, "identity": {"type": "SystemAssigned"}, "properties": {"state": "Enabled", "definition": {
    "$schema": "https://schema.management.azure.com/providers/Microsoft.Logic/schemas/2016-06-01/workflowdefinition.json#", "contentVersion": "1.0.0.0",
    "triggers": {"every": {"type": "Recurrence", "recurrence": {"frequency": "Minute", "interval": 15}}},
    "actions": {"vm": http("GET", vm + "?api-version=2024-07-01"), "state": http("GET", vm + "/instanceView?api-version=2024-07-01", {"vm": ["Succeeded"]}),
                "late": {"type": "If", "runAfter": {"state": ["Succeeded"]}, "actions": {"deallocate": off}, "else": {"actions": {}},
                         "expression": {"or": [{"and": [{"equals": [running, True]}, {"equals": [late, True]}]}, {"equals": [stopped, True]}]}}}}}}))
PY
)
url="https://management.azure.com/subscriptions/$sub/resourceGroups/$rg/providers/Microsoft.Logic/workflows/$app?api-version=2019-05-01"
who=$(az rest --method put --url "$url" --body "$body" --query identity.principalId -o tsv)
for _ in 1 2 3 4 5 6; do
  az role assignment create --assignee-object-id "$who" --assignee-principal-type ServicePrincipal --role "Backplane VM self-deallocate" --scope "$vmid" -o none && { echo "ci-azure: the lease timer is on" >&2; exit 0; }
  sleep 10
done
echo "ci-azure: the lease timer has no role on the VM" >&2; exit 1
