#!/bin/bash
# The Azure VM that takes ci.yml's Windows jobs when our own Windows machine is busy (docs/ci.md, "More machines when jobs wait"). Needs `az`, logged in.
#   vm.sh create     the VM, in a network of its own: no public address, nothing let in, no other VM beside it; its identity can only read and deallocate itself
#   vm.sh setup [COMMIT]   the build tools, scripts/runners/setup-windows.ps1 (role ci, a standard account), the idle watchdog, and the lease timer. Safe to run again.
#                    BP_CI_LABEL=backplane-trial gives the runner that label in place of the fleet's, to try it from a branch
#   vm.sh start | lease [MINUTES] | stop | state
# Names, size and group: ~/.config/bp-ci/azure.env (AZ_RG, AZ_VM, AZ_LOCATION, AZ_SIZE, AZ_RUNNER, AZ_ADMIN). They are not in this repository.
# What ends the bill, each on its own: pool.py's `stop` after the last job; the watchdog on the VM (AZ_IDLE minutes without a job: it deallocates its own VM);
# and a timer in Azure, which needs neither this machine nor the VM: every 15 minutes it deallocates the VM when the time in its tag bp-ci-until has passed.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
AZ_IDLE=10; AZ_LEASE_MIN=90
# shellcheck disable=SC1091
. "$HOME/.config/bp-ci/azure.env"
: "${AZ_RG:?in azure.env}" "${AZ_VM:?in azure.env}" "${AZ_LOCATION:?in azure.env}" "${AZ_SIZE:?in azure.env}" "${AZ_RUNNER:?in azure.env}" "${AZ_ADMIN:?in azure.env}"
say() { echo "ci-azure: $*" >&2; }
until_tag() { date -u -d "+${1:-$AZ_LEASE_MIN} minutes" +%Y-%m-%dT%H:%M:%SZ; }
id() { az vm show -g "$AZ_RG" -n "$AZ_VM" --query id -o tsv; }
lease() { az tag update --resource-id "$(id)" --operation Merge --tags "bp-ci-until=$(until_tag "${1:-}")" -o none; }
state() { az vm get-instance-view -g "$AZ_RG" -n "$AZ_VM" --query "instanceView.statuses[?starts_with(code,'PowerState/')].code|[0]" -o tsv | sed 's#PowerState/##'; }
# run FILE [name=value...]: a PowerShell script on the VM as SYSTEM, its output; it passed when its last words are "bp-ok" (Azure tells no exit code, and
# tools write to the error stream when all is well)
run() { local f=$1 out; shift; out=$(az vm run-command invoke -g "$AZ_RG" -n "$AZ_VM" --command-id RunPowerShellScript --scripts "@$f" ${1:+--parameters "$@"} -o json)
  python3 -I -c 'import json,sys
v = json.load(sys.stdin)["value"]; print("\n".join(x["message"] for x in v if x.get("message")))
sys.exit(0 if any("StdOut" in x["code"] and (x.get("message") or "").rstrip().endswith("bp-ok") for x in v) else 1)' <<< "$out"; }
case "${1:-}" in
create)
  az vm show -g "$AZ_RG" -n "$AZ_VM" -o none 2>/dev/null && { say "$AZ_VM is there"; exit 0; }
  az network nsg create -g "$AZ_RG" -l "$AZ_LOCATION" -n "$AZ_VM-nsg" -o none
  az network nsg rule create -g "$AZ_RG" --nsg-name "$AZ_VM-nsg" -n nothing-in --priority 100 --direction Inbound --access Deny --protocol '*' --destination-port-ranges '*' --source-address-prefixes '*' -o none
  az network vnet create -g "$AZ_RG" -l "$AZ_LOCATION" -n "$AZ_VM-vnet" --address-prefixes 10.77.0.0/24 -o none
  az network vnet subnet create -g "$AZ_RG" --vnet-name "$AZ_VM-vnet" -n ci --address-prefixes 10.77.0.0/28 --network-security-group "$AZ_VM-nsg" --default-outbound-access true -o none
  # an administrator Azure asks for and nobody uses: a random password, kept nowhere
  az vm create -g "$AZ_RG" -l "$AZ_LOCATION" -n "$AZ_VM" --computer-name "$AZ_RUNNER" --size "$AZ_SIZE" --image MicrosoftWindowsServer:WindowsServer:2022-datacenter-azure-edition:latest \
    --os-disk-size-gb 128 --storage-sku Premium_LRS --vnet-name "$AZ_VM-vnet" --subnet ci --nsg "" --public-ip-address "" --assign-identity '[system]' \
    --admin-username "$AZ_ADMIN" --admin-password "$(head -c 30 /dev/urandom | base64 | tr -d '/+=')aA1!" --tags purpose=ci "bp-ci-until=$(until_tag 180)" -o none
  who=$(az vm show -g "$AZ_RG" -n "$AZ_VM" --query identity.principalId -o tsv)
  for _ in 1 2 3 4 5 6; do az role assignment create --assignee-object-id "$who" --assignee-principal-type ServicePrincipal --role "Backplane VM self-deallocate" --scope "$(id)" -o none && break; sleep 10; done
  say "created $AZ_VM ($AZ_SIZE)";;
start) lease; az vm start -g "$AZ_RG" -n "$AZ_VM" -o none;;
lease) lease "${2:-}";;
stop) az vm deallocate -g "$AZ_RG" -n "$AZ_VM" -o none; state;;
state) state;;
setup)
  # what the VM installs is what is on GitHub at this commit, not files of this machine
  commit=${2:-$(git -C "$here" rev-parse origin/main)}
  lease 120; run "$here/bootstrap.ps1"
  token=$(gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token)
  run "$here/runner.ps1" "Commit=$commit" "Token=$token" "Name=$AZ_RUNNER" "Idle=$AZ_IDLE" "Label=${BP_CI_LABEL:-backplane}"
  bash "$here/lease-timer.sh" "$AZ_RG" "$AZ_VM" "$AZ_LOCATION"
  # the sign-in at boot, where the runner works, begins with a restart
  az vm restart -g "$AZ_RG" -n "$AZ_VM" -o none;;
run) shift; run "$@";;
*) sed -n '2,10p' "$0"; exit 2;;
esac
